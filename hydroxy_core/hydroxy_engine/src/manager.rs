use anyhow::Result;
use hydroxy_config::HydroxyConfig;
use hydroxy_dht::DHTHandle;
use hydroxy_storage_io::{TorrentDirData, android_saf};
use hydroxy_utils::torrent_info::TorrentInfo;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::{
    control::TorrentControlRegistry,
    limitations::EngineLimits,
    lpd::LPDHandle,
    peer_listener::InboundTorrentRegistry,
    queue::DownloadQueueManager,
    stats::{stats::StorageTargetSnapshot, stats_registry::StatsRegistry},
    torrent_task::TorrentTask,
};

pub struct Manager {}

impl Manager {
    pub async fn start(
        stats_registry: Arc<StatsRegistry>,
        control_registry: Arc<TorrentControlRegistry>,
        inbound_registry: Arc<InboundTorrentRegistry>,
        queue_manager: Arc<DownloadQueueManager>,
        engine_limits: Arc<EngineLimits>,
        listen_port: u16,
        dht_handle: Option<DHTHandle>,
        lpd_handle: Option<LPDHandle>,
    ) -> Result<()> {
        info!(target: "major", "Hydroxy Engine Started...");

        let active_torrents = Arc::new(Mutex::new(HashSet::<[u8; 20]>::new()));
        // Cache (modified_time, info_hash) by path so unchanged .torrent files already
        // running in active_torrents are not read into memory and re-parsed every minute.
        let mut known_files: HashMap<PathBuf, (Option<SystemTime>, [u8; 20])> = HashMap::new();

        // Check watch directory periodically every minute (or immediately when triggered)
        let mut scan_interval = tokio::time::interval(Duration::from_secs(60));
        let shutdown_notify = control_registry.shutdown_notify();
        let rescan_notify = control_registry.rescan_notify();

        loop {
            tokio::select! {
                _ = scan_interval.tick() => {},
                _ = rescan_notify.notified() => {},
                _ = shutdown_notify.notified() => {
                    info!(target: "major", "Watch directory scanner stopped for shutdown");
                    break;
                }
            }

            if control_registry.is_shutting_down() {
                info!(target: "major", "Watch directory scanner stopped for shutdown");
                break;
            }

            let config = match HydroxyConfig::init() {
                Ok(cfg) => cfg,
                Err(e) => {
                    warn!("Failed to load config in watchdir scanner: {}", e);
                    continue;
                }
            };

            queue_manager
                .update_config(
                    config.effective_max_active_downloads(),
                    config.limitations.dont_count_slow_torrents,
                    config.limitations.slow_dl_rate_threshold_bytes(),
                    std::time::Duration::from_secs(
                        config.limitations.slow_torrent_inactive_timer_secs,
                    ),
                )
                .await;
            queue_manager
                .set_max_active_uploads(config.limitations.max_active_uploads)
                .await;
            engine_limits.update_from_limitations(&config.limitations);

            let mut seen_paths: HashSet<PathBuf> = HashSet::new();
            let prev_storages = stats_registry.snapshot_storages().unwrap_or_default();
            let mut discovered_storages: Vec<StorageTargetSnapshot> =
                Vec::with_capacity(config.storage_config.len());

            for storage in &config.storage_config {
                let watch_dir = storage.watch_directory.clone();
                if android_saf::is_saf_path(&watch_dir) {
                    let wd = watch_dir.clone();
                    let res = tokio::task::spawn_blocking(move || android_saf::saf_mkdirs(&wd))
                        .await
                        .map_err(|e| std::io::Error::other(e.to_string()));
                    if let Err(e) = res.and_then(|r| r) {
                        warn!(
                            "Failed to create SAF watch directory '{}' [storage: {}]: {}",
                            watch_dir, storage.name, e
                        );
                        continue;
                    }
                } else if let Err(e) = std::fs::create_dir_all(&watch_dir) {
                    warn!(
                        "Failed to create watch directory '{}' [storage: {}]: {}",
                        watch_dir, storage.name, e
                    );
                    continue;
                }

                let download_dir = storage.download_directory.clone();
                if android_saf::is_saf_path(&download_dir) {
                    let dd = download_dir.clone();
                    let _ = tokio::task::spawn_blocking(move || android_saf::saf_mkdirs(&dd)).await;
                } else if let Err(e) = std::fs::create_dir_all(&download_dir) {
                    warn!(
                        "Failed to create download directory '{}' [storage: {}]: {}",
                        download_dir, storage.name, e
                    );
                    continue;
                }

                let max_depth = if storage.watch_directory_max_depth == 0 {
                    3
                } else {
                    storage.watch_directory_max_depth
                };

                let torrents_dir_paths =
                    match TorrentDirData::scan_paths(&watch_dir, &download_dir, max_depth).await {
                        Ok(data) => {
                            let mut categories: Vec<String> = data
                                .iter()
                                .map(|d| d.dir_name.trim().to_string())
                                .filter(|c| !c.is_empty() && c != ".")
                                .collect();
                            categories.sort();
                            categories.dedup();
                            discovered_storages.push(StorageTargetSnapshot {
                                name: storage.name.clone(),
                                watch_directory: storage.watch_directory.clone(),
                                download_directory: storage.download_directory.clone(),
                                temp_directory: storage.temp_directory.clone(),
                                max_depth,
                                categories,
                            });
                            data
                        }
                        Err(e) => {
                            warn!(
                                "Failed to scan watch directory '{}' [storage: {}]: {}",
                                watch_dir, storage.name, e
                            );
                            let fallback_cats = prev_storages
                                .iter()
                                .find(|s| s.name == storage.name)
                                .map(|s| s.categories.clone())
                                .unwrap_or_default();
                            discovered_storages.push(StorageTargetSnapshot {
                                name: storage.name.clone(),
                                watch_directory: storage.watch_directory.clone(),
                                download_directory: storage.download_directory.clone(),
                                temp_directory: storage.temp_directory.clone(),
                                max_depth,
                                categories: fallback_cats,
                            });
                            continue;
                        }
                    };

                let temp_base_dir: Option<String> = storage
                    .temp_directory
                    .as_ref()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                for torrent_dir in torrents_dir_paths {
                    for entry in torrent_dir.torrent_entries {
                        seen_paths.insert(entry.path.clone());

                        if let Some((cached_mtime, cached_hash)) = known_files.get(&entry.path) {
                            if *cached_mtime == entry.modified
                                && active_torrents.lock().await.contains(cached_hash)
                            {
                                continue;
                            }
                        }

                        let raw_bytes = if android_saf::is_saf_path_ref(&entry.path) {
                            let p = entry.path.to_string_lossy().to_string();
                            match tokio::task::spawn_blocking(move || {
                                android_saf::saf_read_bytes(&p)
                            })
                            .await
                            {
                                Ok(Ok(b)) => b,
                                Ok(Err(e)) => {
                                    warn!(
                                        "Failed to read SAF torrent file {:?}: {}",
                                        entry.path, e
                                    );
                                    continue;
                                }
                                Err(e) => {
                                    warn!(
                                        "Failed to join SAF torrent read {:?}: {}",
                                        entry.path, e
                                    );
                                    continue;
                                }
                            }
                        } else {
                            match tokio::fs::read(&entry.path).await {
                                Ok(b) => b,
                                Err(e) => {
                                    warn!("Failed to read torrent file {:?}: {}", entry.path, e);
                                    continue;
                                }
                            }
                        };

                        let final_dir =
                            if torrent_dir.dir_name.is_empty() || torrent_dir.dir_name == "." {
                                download_dir.clone()
                            } else {
                                format!("{}/{}", &download_dir, &torrent_dir.dir_name)
                            };

                        let temp_dir = temp_base_dir.as_ref().map(|base| {
                            if torrent_dir.dir_name.is_empty() || torrent_dir.dir_name == "." {
                                base.clone()
                            } else {
                                format!("{}/{}", base, &torrent_dir.dir_name)
                            }
                        });

                        let torrent_info = match TorrentInfo::parse_torrent_file(raw_bytes) {
                            Ok(info) => info,
                            Err(e) => {
                                warn!(
                                    "Failed to parse torrent file in {}: {}",
                                    torrent_dir.dir_name, e
                                );
                                continue;
                            }
                        };

                        let info_hash = torrent_info.other_infos.info_hash;
                        known_files.insert(entry.path, (entry.modified, info_hash));

                        let mut active = active_torrents.lock().await;
                        if active.contains(&info_hash) {
                            continue; // Already has a running TorrentTask
                        }
                        active.insert(info_hash);
                        drop(active);

                        let info_hash_sha1 =
                            hydroxy_utils::torrent_info::OtherInfos::to_sha1(&info_hash);
                        info!(
                            target: "major",
                            "Torrent found in watch dir: '{}' ({}) [storage: '{}', category: '{}']",
                            torrent_info.info.name,
                            info_hash_sha1,
                            storage.name,
                            if torrent_dir.dir_name.is_empty() { "default" } else { &torrent_dir.dir_name }
                        );

                        let category = torrent_dir.dir_name.clone();

                        let torrent_task = TorrentTask {
                            info_hash,
                            storage: storage.name.clone(),
                            final_dir,
                            temp_dir,
                            category,
                            stats_registry: stats_registry.clone(),
                            control_registry: control_registry.clone(),
                            listen_port,
                            inbound_registry: inbound_registry.clone(),
                            queue_manager: queue_manager.clone(),
                            limits: engine_limits.clone(),
                            dht_handle: dht_handle.clone(),
                            lpd_handle: lpd_handle.clone(),
                        };

                        let active_torrents_ref = active_torrents.clone();
                        // Spawning a torrent task for each newly detected torrent
                        tokio::spawn(async move {
                            let res = torrent_task.start(torrent_info).await;
                            if let Err(e) = res {
                                warn!(target: "major", "Torrent task failed: {}", e);
                            }
                            active_torrents_ref.lock().await.remove(&info_hash);
                        });
                    }

                    // Also scan categorized `.magnet` stub files for BEP 0009 metadata discovery
                    if !torrent_dir.dir_name.is_empty() && torrent_dir.dir_name != "." {
                        for entry in torrent_dir.magnet_entries {
                            seen_paths.insert(entry.path.clone());

                            if let Some((cached_mtime, cached_hash)) = known_files.get(&entry.path)
                            {
                                if *cached_mtime == entry.modified
                                    && active_torrents.lock().await.contains(cached_hash)
                                {
                                    continue;
                                }
                            }

                            let raw_text = if android_saf::is_saf_path_ref(&entry.path) {
                                let p = entry.path.to_string_lossy().to_string();
                                match tokio::task::spawn_blocking(move || {
                                    android_saf::saf_read_bytes(&p)
                                })
                                .await
                                {
                                    Ok(Ok(b)) => String::from_utf8_lossy(&b).into_owned(),
                                    Ok(Err(e)) => {
                                        warn!(
                                            "Failed to read SAF magnet file {:?}: {}",
                                            entry.path, e
                                        );
                                        continue;
                                    }
                                    Err(e) => {
                                        warn!(
                                            "Failed to join SAF magnet read {:?}: {}",
                                            entry.path, e
                                        );
                                        continue;
                                    }
                                }
                            } else {
                                match tokio::fs::read_to_string(&entry.path).await {
                                    Ok(t) => t,
                                    Err(e) => {
                                        warn!("Failed to read magnet file {:?}: {}", entry.path, e);
                                        continue;
                                    }
                                }
                            };

                            let spec = match hydroxy_utils::magnet::MagnetFileSpec::parse(&raw_text)
                            {
                                Ok(s) => s,
                                Err(e) => {
                                    warn!(
                                        "Failed to parse magnet file {:?} in {}: {}",
                                        entry.path, torrent_dir.dir_name, e
                                    );
                                    continue;
                                }
                            };

                            let info_hash = spec.magnet.info_hash;

                            // If a full `.torrent` file for this info_hash already exists on disk, clean up the stub
                            let has_torrent_file = known_files.iter().any(|(p, (_, ih))| {
                                *ih == info_hash
                                    && p != &entry.path
                                    && p.extension()
                                        .and_then(|e| e.to_str())
                                        .map(|e| e.eq_ignore_ascii_case("torrent"))
                                        .unwrap_or(false)
                            });
                            if has_torrent_file {
                                if android_saf::is_saf_path_ref(&entry.path) {
                                    let p = entry.path.to_string_lossy().to_string();
                                    let _ = tokio::task::spawn_blocking(move || {
                                        let _ = android_saf::saf_delete(&p);
                                    })
                                    .await;
                                } else {
                                    let _ = tokio::fs::remove_file(&entry.path).await;
                                }
                                continue;
                            }

                            known_files.insert(entry.path.clone(), (entry.modified, info_hash));

                            let mut active = active_torrents.lock().await;
                            if active.contains(&info_hash) {
                                continue;
                            }
                            active.insert(info_hash);
                            drop(active);

                            let final_dir = format!("{}/{}", &download_dir, &torrent_dir.dir_name);
                            let temp_dir = temp_base_dir
                                .as_ref()
                                .map(|base| format!("{}/{}", base, &torrent_dir.dir_name));
                            let watch_cat_dir =
                                std::path::Path::new(&watch_dir).join(&torrent_dir.dir_name);
                            let category = torrent_dir.dir_name.clone();

                            let torrent_task = TorrentTask {
                                info_hash,
                                storage: storage.name.clone(),
                                final_dir,
                                temp_dir,
                                category,
                                stats_registry: stats_registry.clone(),
                                control_registry: control_registry.clone(),
                                listen_port,
                                inbound_registry: inbound_registry.clone(),
                                queue_manager: queue_manager.clone(),
                                limits: engine_limits.clone(),
                                dht_handle: dht_handle.clone(),
                                lpd_handle: lpd_handle.clone(),
                            };

                            let active_torrents_ref = active_torrents.clone();
                            let stub_path = entry.path.clone();
                            tokio::spawn(async move {
                                let res = torrent_task
                                    .start_magnet(spec, watch_cat_dir, stub_path)
                                    .await;
                                if let Err(e) = res {
                                    warn!(target: "major", "Magnet task failed: {}", e);
                                }
                                active_torrents_ref.lock().await.remove(&info_hash);
                            });
                        }
                    }
                }
            }

            stats_registry.set_storages(discovered_storages);
            known_files.retain(|path, _| seen_paths.contains(path));
        }

        Ok(())
    }
}
