use hydroxy_storage_io::{
    android_saf, file_region::FileRegion, parts_file::PartsFile, piece_io::PieceIO,
};
use sha1::{Digest, Sha1};
use std::path::Path;
use std::time::{Duration, Instant};
use tracing::info;

use crate::stats::stats_registry::StatsRegistry;

const RECHECK_PROGRESS_UPDATE_INTERVAL: Duration = Duration::from_millis(250);

pub struct RecheckResult {
    pub bitfield: Vec<u8>,
    pub completed_pieces: usize,
    pub completed_bytes: u64,
}

pub async fn verify_torrent_data_on_disk(
    file_map: &[FileRegion],
    piece_hashes: &[u8],
    piece_length: u32,
    total_torrent_size: u64,
    total_pieces: usize,
    parts_file: Option<&PartsFile>,
    progress_target: Option<(&StatsRegistry, &str)>,
) -> RecheckResult {
    let num_bytes = (total_pieces + 7) / 8;
    let mut bitfield = vec![0u8; num_bytes];
    let mut completed_pieces = 0usize;
    let mut completed_bytes = 0u64;

    // Pre-check which non-skipped files exist on disk so missing/skipped pieces
    // can be skipped in O(1) without repeated File::open syscalls.
    let mut region_exists = Vec::with_capacity(file_map.len());
    let mut any_file_exists = false;
    for r in file_map {
        let exists = if r.is_padding || r.skipped {
            false
        } else if android_saf::is_saf_path(&r.path) {
            let p = r.path.clone();
            tokio::task::spawn_blocking(move || android_saf::saf_exists(&p))
                .await
                .unwrap_or(false)
        } else {
            Path::new(&r.path).exists()
        };
        if exists {
            any_file_exists = true;
        }
        region_exists.push(exists);
    }

    if !any_file_exists {
        info!("No existing files found on disk for torrent. Recheck skipped (0% complete).");
        return RecheckResult {
            bitfield,
            completed_pieces: 0,
            completed_bytes: 0,
        };
    }

    info!(
        "Existing files found on disk. Rechecking {} pieces against SHA-1...",
        total_pieces
    );

    if let Some((registry, info_hash)) = progress_target {
        registry.update_recheck_progress(info_hash, 0, total_pieces, &bitfield, 0, 0);
    }

    let piece_len_u64 = piece_length as u64;
    let mut last_report = Instant::now();

    for piece_idx in 0..total_pieces {
        let p_start = piece_idx as u64 * piece_len_u64;
        let p_end = (p_start + piece_len_u64).min(total_torrent_size);

        // A piece can only be valid if every overlapping non-skipped file exists on disk.
        let mut overlaps_existing_wanted = false;
        let mut missing_wanted_file = false;
        for (i, r) in file_map.iter().enumerate() {
            let r_end = r.offset_in_torrent + r.length;
            if p_start >= r_end || p_end <= r.offset_in_torrent {
                continue;
            }
            if !r.is_padding && !r.skipped {
                if region_exists[i] {
                    overlaps_existing_wanted = true;
                } else {
                    missing_wanted_file = true;
                    break;
                }
            }
        }

        if overlaps_existing_wanted && !missing_wanted_file {
            let piece_data_opt = match PieceIO::read_piece_from_disk_with_parts(
                file_map,
                piece_idx as u32,
                piece_length,
                total_torrent_size,
                parts_file,
            )
            .await
            {
                Ok(opt) => opt,
                Err(_) => None,
            };

            if let Some(piece_data) = piece_data_opt {
                let start = piece_idx * 20;
                let end = start + 20;
                if end <= piece_hashes.len() {
                    let mut expected_hash = [0u8; 20];
                    expected_hash.copy_from_slice(&piece_hashes[start..end]);
                    let is_valid = tokio::task::spawn_blocking(move || {
                        let mut hasher = Sha1::new();
                        hasher.update(&piece_data);
                        let actual_hash = hasher.finalize();
                        actual_hash.as_slice() == expected_hash
                    })
                    .await
                    .unwrap_or(false);

                    if is_valid {
                        let byte_idx = piece_idx / 8;
                        let bit_idx = 7 - (piece_idx % 8);
                        bitfield[byte_idx] |= 1 << bit_idx;
                        completed_pieces += 1;
                        completed_bytes +=
                            crate::piece_assembler::PieceAssembler::actual_piece_length(
                                piece_idx as u32,
                                total_pieces as u32,
                                piece_length,
                                total_torrent_size,
                            ) as u64;
                    }
                }
            }
        }

        if let Some((registry, info_hash)) = progress_target {
            if last_report.elapsed() >= RECHECK_PROGRESS_UPDATE_INTERVAL {
                registry.update_recheck_progress(
                    info_hash,
                    piece_idx + 1,
                    total_pieces,
                    &bitfield,
                    completed_pieces,
                    completed_bytes,
                );
                last_report = Instant::now();
            }
        }

        tokio::task::yield_now().await;
    }

    if let Some((registry, info_hash)) = progress_target {
        registry.update_recheck_progress(
            info_hash,
            total_pieces,
            total_pieces,
            &bitfield,
            completed_pieces,
            completed_bytes,
        );
    }

    let progress = if total_pieces > 0 {
        (completed_pieces as f64 / total_pieces as f64) * 100.0
    } else {
        0.0
    };

    info!(
        target: "major",
        "Recheck complete: {}/{} pieces valid on disk ({:.1}%, {} bytes)",
        completed_pieces, total_pieces, progress, completed_bytes
    );

    RecheckResult {
        bitfield,
        completed_pieces,
        completed_bytes,
    }
}
