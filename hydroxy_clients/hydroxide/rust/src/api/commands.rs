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
) -> Result<String, String> {
    let Some(state) = get_engine_state() else {
        return Err("Engine is not initialized yet.".to_string());
    };

    let parsed = hydroxy_utils::torrent_info::TorrentInfo::parse_torrent_file(bytes.clone())
        .map_err(|e| format!("Invalid .torrent file: {e}"))?;
    let info_hash = hydroxy_utils::torrent_info::OtherInfos::to_sha1(&parsed.other_infos.info_hash);

    let config = HydroxyConfig::init().map_err(|e| e.to_string())?;
    let target_storage = config
        .get_storage(&storage)
        .or_else(|| config.default_storage())
        .ok_or_else(|| "No storage target configured.".to_string())?;

    let sanitized_cat = category.trim().trim_matches('/').replace("..", "");
    let final_cat = if sanitized_cat.is_empty() {
        "General"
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

    add_torrent_bytes_cmd(file_name, bytes, storage, category)
}
