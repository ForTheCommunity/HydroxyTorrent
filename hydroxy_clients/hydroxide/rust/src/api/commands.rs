use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use crate::runtime::get_engine_state;
use hydroxy_config::HydroxyConfig;
use hydroxy_engine::{
    control::TorrentCommand,
    remote::api::{remove_dottorrent_from_dir, remove_downloaded_content, remove_state_file},
};
use hydroxy_storage_io::android_saf;
use tracing::info;

pub fn pause_torrent_cmd(info_hash: String) -> bool {
    let Some(state) = get_engine_state() else {
        return false;
    };
    state.runtime.block_on(async {
        if state
            .controls
            .send_command(&info_hash, TorrentCommand::Pause)
            .await
        {
            state
                .stats
                .set_status(&info_hash, Some("paused".to_string()));
            true
        } else {
            false
        }
    })
}

pub fn resume_torrent_cmd(info_hash: String) -> bool {
    let Some(state) = get_engine_state() else {
        return false;
    };
    state.runtime.block_on(async {
        if state
            .controls
            .send_command(&info_hash, TorrentCommand::Resume)
            .await
        {
            state.stats.set_status(&info_hash, None);
            true
        } else {
            false
        }
    })
}

pub fn recheck_torrent_cmd(info_hash: String) -> bool {
    let Some(state) = get_engine_state() else {
        return false;
    };
    state.runtime.block_on(async {
        state
            .controls
            .send_command(&info_hash, TorrentCommand::Recheck)
            .await
    })
}

pub fn reannounce_torrent_cmd(info_hash: String) -> bool {
    let Some(state) = get_engine_state() else {
        return false;
    };
    state.runtime.block_on(async {
        state
            .controls
            .send_command(&info_hash, TorrentCommand::Reannounce)
            .await
    })
}

pub fn set_sequential_cmd(info_hash: String, sequential: bool) -> bool {
    let Some(state) = get_engine_state() else {
        return false;
    };
    state.runtime.block_on(async {
        if state
            .controls
            .send_command(&info_hash, TorrentCommand::SetSequential(sequential))
            .await
        {
            state.stats.set_sequential(&info_hash, sequential);
            true
        } else {
            false
        }
    })
}

pub fn set_super_seeding_cmd(info_hash: String, super_seeding: bool) -> bool {
    let Some(state) = get_engine_state() else {
        return false;
    };
    state.runtime.block_on(async {
        if state
            .controls
            .send_command(&info_hash, TorrentCommand::SetSuperSeeding(super_seeding))
            .await
        {
            state.stats.set_super_seeding(&info_hash, super_seeding);
            true
        } else {
            false
        }
    })
}

pub fn set_torrent_limits_cmd(
    info_hash: String,
    max_download_speed_kbps: u64,
    max_upload_speed_kbps: u64,
    max_peers: u32,
) -> bool {
    let Some(state) = get_engine_state() else {
        return false;
    };
    state.runtime.block_on(async {
        if state
            .controls
            .send_command(
                &info_hash,
                TorrentCommand::SetLimits {
                    max_download_speed_kbps,
                    max_upload_speed_kbps,
                    max_peers: max_peers as usize,
                },
            )
            .await
        {
            state.stats.set_limits(
                &info_hash,
                max_download_speed_kbps,
                max_upload_speed_kbps,
                max_peers as usize,
            );
            true
        } else {
            false
        }
    })
}

pub fn set_file_priorities_cmd(info_hash: String, file_ids: Vec<u32>, priorities: Vec<u8>) -> bool {
    let Some(state) = get_engine_state() else {
        return false;
    };
    let updates: Vec<(usize, u8)> = file_ids
        .into_iter()
        .zip(priorities)
        .map(|(id, p)| (id as usize, p.min(3)))
        .collect();
    if updates.is_empty() {
        return false;
    }
    state.runtime.block_on(async {
        state
            .controls
            .send_command(&info_hash, TorrentCommand::SetFilePriorities(updates))
            .await
    })
}

pub fn remove_torrent_cmd(info_hash: String, delete_files: bool) -> bool {
    let Some(state) = get_engine_state() else {
        return false;
    };

    state.runtime.block_on(async {
        let torrent_snap = state.stats.snapshot_torrent(&info_hash);
        let file_stats = state.stats.snapshot_files(&info_hash);
        let file_paths: Vec<String> = file_stats.into_iter().map(|f| f.path).collect();

        if state
            .controls
            .send_command(&info_hash, TorrentCommand::Remove)
            .await
        {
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

            let matching_storages: Vec<&hydroxy_config::StorageConfig> =
                if let Some(st) = config.get_storage(storage_name) {
                    vec![st]
                } else {
                    config.storage_config.iter().collect()
                };

            for storage in matching_storages {
                let watch_dir = PathBuf::from(&storage.watch_directory);
                remove_dottorrent_from_dir(&watch_dir, &info_hash).await;

                if delete_files {
                    let download_dir = PathBuf::from(&storage.download_directory);
                    remove_downloaded_content(&download_dir, category, name, &file_paths).await;

                    if let Some(ref temp_dir_str) = storage.temp_directory
                        && !temp_dir_str.trim().is_empty()
                    {
                        let temp_dir = PathBuf::from(temp_dir_str);
                        remove_downloaded_content(&temp_dir, category, name, &file_paths).await;
                    }
                }
            }
        }

        let removed_name = torrent_snap
            .as_ref()
            .map(|s| s.name.as_str())
            .unwrap_or("Unknown");
        state.stats.unregister_torrent(&info_hash);
        state.controls.unregister(&info_hash);

        info!(
            target: "major",
            "Torrent removed: '{}' ({}) [delete_files: {}]",
            removed_name,
            info_hash,
            delete_files
        );

        true
    })
}

pub fn add_torrent_bytes_cmd(
    file_name: String,
    bytes: Vec<u8>,
    storage: String,
    category: String,
    sequential: bool,
    file_priorities: Option<Vec<u8>>,
) -> Result<String, String> {
    let Some(state) = get_engine_state() else {
        return Err("Engine is not initialized yet.".to_string());
    };

    let parsed = hydroxy_utils::torrent_info::TorrentInfo::parse_torrent_file(bytes.clone())
        .map_err(|e| format!("Invalid .torrent file: {e}"))?;
    let info_hash = hydroxy_utils::torrent_info::OtherInfos::to_sha1(&parsed.other_infos.info_hash);

    if sequential || file_priorities.is_some() {
        let parsed_for_state = parsed.clone();
        let ih_for_state = info_hash.clone();
        let prios_for_state = file_priorities.clone();
        state.runtime.block_on(async move {
            if let Ok(mut hot) =
                hydroxy_state::TorrentState::load_state(&ih_for_state, &parsed_for_state).await
            {
                if sequential {
                    hot.sequential = 1;
                }
                if let Some(ref prios) = prios_for_state {
                    let file_count = parsed_for_state.info.files.len().max(1);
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
        });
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
            .map_err(|e| format!("Failed to create SAF watch category directory: {e}"))?;
        android_saf::saf_write_bytes(&dest_file.to_string_lossy(), &bytes)
            .map_err(|e| format!("Failed to save .torrent file into SAF watch directory: {e}"))?;
    } else {
        std::fs::create_dir_all(&dest_dir)
            .map_err(|e| format!("Failed to create watch category directory: {e}"))?;
        std::fs::write(&dest_file, &bytes)
            .map_err(|e| format!("Failed to save .torrent file into watch directory: {e}"))?;
    }

    state.controls.trigger_rescan();
    info!(
        target: "major",
        "Added torrent '{}' ({}) into [{} / {}]",
        parsed.info.name,
        info_hash,
        target_storage.name,
        final_cat
    );

    Ok(info_hash)
}

pub fn add_torrent_file_cmd(
    file_path: String,
    storage: String,
    category: String,
) -> Result<String, String> {
    let src = Path::new(file_path.trim());
    if !src.exists() || !src.is_file() {
        return Err(format!("File does not exist: {}", src.display()));
    }
    let bytes =
        std::fs::read(src).map_err(|e| format!("Failed to read {}: {}", src.display(), e))?;
    let file_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("added.torrent")
        .to_string();

    add_torrent_bytes_cmd(file_name, bytes, storage, category, false, None)
}

pub fn fetch_magnet_metadata_cmd(magnet_uri: String, timeout_secs: u32) -> Result<Vec<u8>, String> {
    let Some(state) = get_engine_state() else {
        return Err("Engine is not initialized yet.".to_string());
    };
    let dht_handle = state.controls.dht_handle();
    let (_name, bytes) = state.runtime.block_on(async {
        hydroxy_engine::ut_metadata::fetch_magnet_metadata_bytes(
            &magnet_uri,
            dht_handle,
            timeout_secs as u64,
        )
        .await
    })?;
    Ok(bytes)
}

pub fn add_magnet_cmd(
    magnet_uri: String,
    storage: String,
    category: String,
    sequential: bool,
) -> Result<String, String> {
    let Some(state) = get_engine_state() else {
        return Err("Engine is not initialized yet.".to_string());
    };

    let lines: Vec<&str> = magnet_uri
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Err("Magnet URI is required.".to_string());
    }

    let mut parsed_magnets = Vec::with_capacity(lines.len());
    for line in lines {
        let parsed = hydroxy_utils::magnet::MagnetUri::parse(line)
            .map_err(|e| format!("Invalid magnet URI: {e}"))?;
        if !parsed_magnets
            .iter()
            .any(|m: &hydroxy_utils::magnet::MagnetUri| m.info_hash == parsed.info_hash)
        {
            parsed_magnets.push(parsed);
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
            .map_err(|e| format!("Failed to create SAF watch category directory: {e}"))?;
    } else {
        std::fs::create_dir_all(&dest_dir)
            .map_err(|e| format!("Failed to create watch category directory: {e}"))?;
    }

    let mut first_hash = String::new();
    for magnet in parsed_magnets {
        let ih_hex = magnet.info_hash_hex();
        if first_hash.is_empty() {
            first_hash = ih_hex.clone();
        }
        let spec = hydroxy_utils::magnet::MagnetFileSpec {
            magnet,
            sequential,
            paused: false,
        };
        let content = spec.to_file_content();
        let dest_file = dest_dir.join(format!("{ih_hex}.magnet"));
        if is_saf {
            android_saf::saf_write_bytes(&dest_file.to_string_lossy(), content.as_bytes())
                .map_err(|e| {
                    format!("Failed to save .magnet file into SAF watch directory: {e}")
                })?;
        } else {
            std::fs::write(&dest_file, content.as_bytes())
                .map_err(|e| format!("Failed to save .magnet file into watch directory: {e}"))?;
        }
        info!(
            target: "major",
            "Added magnet ({}) into [{} / {}]",
            ih_hex,
            target_storage.name,
            final_cat
        );
    }

    state.controls.trigger_rescan();
    Ok(first_hash)
}
