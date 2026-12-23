use std::path::Path;

use hydroxy_utils::torrent_info::TorrentInfo;

use crate::android_saf;

/// Suffix appended to incomplete files on
/// POSIX/Windows/Android(SAF) filesystems until all
/// pieces overlapping that file are verified on disk.
pub const INCOMPLETE_FILE_SUFFIX: &str = ".hot_part";

#[derive(Clone)]
pub struct FileRegion {
    // full active path on disk (may end with `.hot_part` while incomplete)
    pub path: String,
    // where this file starts in the flat stream
    pub offset_in_torrent: u64,
    pub length: u64,
    // when true (`priority == 0` / Skip), boundary piece bytes are stored in `.parts`
    // instead of creating this file or its parent folders on disk.
    pub skipped: bool,
    // BEP 0047 padding file: virtual all-zero bytes never written to disk or `.parts`.
    pub is_padding: bool,
}

impl FileRegion {
    /// Returns the canonical (final) path without any trailing `.hot_part` suffix.
    pub fn final_path(&self) -> &str {
        self.path
            .strip_suffix(INCOMPLETE_FILE_SUFFIX)
            .unwrap_or(&self.path)
    }

    /// Returns the `.hot_part` path corresponding to this file.
    pub fn incomplete_path(&self) -> String {
        format!("{}{}", self.final_path(), INCOMPLETE_FILE_SUFFIX)
    }

    /// Returns `true` if `self.path` currently carries the `.hot_part` suffix.
    pub fn is_incomplete_path(&self) -> bool {
        self.path.ends_with(INCOMPLETE_FILE_SUFFIX)
    }

    /// Returns the inclusive `(first_piece, last_piece)` range covering this file,
    /// or `None` for zero-length files or zero `piece_length`.
    pub fn piece_range(&self, piece_length: u64) -> Option<(usize, usize)> {
        if self.length == 0 || piece_length == 0 {
            return None;
        }
        let first = (self.offset_in_torrent / piece_length) as usize;
        let last = ((self.offset_in_torrent + self.length - 1) / piece_length) as usize;
        Some((first, last))
    }

    /// Checks whether every piece overlapping this file is set to `1` in `bitfield`.
    pub fn is_complete_in_bitfield(&self, bitfield: &[u8], piece_length: u64) -> bool {
        let Some((first, last)) = self.piece_range(piece_length) else {
            return true;
        };
        for p in first..=last {
            let byte_idx = p / 8;
            let bit_idx = 7 - (p % 8);
            if byte_idx >= bitfield.len() || (bitfield[byte_idx] & (1 << bit_idx)) == 0 {
                return false;
            }
        }
        true
    }

    /// Assigns `.hot_part` to incomplete non-SAF files in `map`, while preserving
    /// pre-existing non-suffixed files already on disk (e.g. from older versions or
    /// user-supplied files for recheck) and renaming any already-complete `.hot_part`
    /// files to their final paths.
    pub fn sync_incomplete_paths(map: &mut [FileRegion], bitfield: &[u8], piece_length: u64) {
        for region in map.iter_mut() {
            if region.is_padding || android_saf::is_saf_path(&region.path) || region.length == 0 {
                continue;
            }
            let final_p = region.final_path().to_string();
            let part_p = format!("{}{}", final_p, INCOMPLETE_FILE_SUFFIX);
            let is_complete =
                !region.skipped && region.is_complete_in_bitfield(bitfield, piece_length);

            if is_complete {
                if Path::new(&part_p).exists() && !Path::new(&final_p).exists() {
                    let _ = std::fs::rename(&part_p, &final_p);
                }
                region.path = final_p;
            } else if Path::new(&final_p).exists() && !Path::new(&part_p).exists() {
                // Keep existing non-suffixed file on disk (backward compatibility / recheck)
                region.path = final_p;
            } else {
                region.path = part_p;
            }
        }
    }

    pub fn build_file_map(torrent_info: &TorrentInfo, root_dir: &str) -> Vec<FileRegion> {
        // for single file torrent.
        if torrent_info.info.files.is_empty() {
            let length = torrent_info.info.length.unwrap_or(0) as u64;
            return vec![FileRegion {
                path: format!("{}/{}", root_dir, torrent_info.info.name),
                offset_in_torrent: 0,
                length,
                skipped: false,
                is_padding: false,
            }];
        }

        // for multi file torrents...
        let mut offset = 0u64;
        torrent_info
            .info
            .files
            .iter()
            .map(|file| {
                let path = format!(
                    "{}/{}/{}",
                    root_dir,
                    torrent_info.info.name,
                    file.path.join("/")
                );
                let is_padding = file.is_padding();

                let file_region = FileRegion {
                    path,
                    offset_in_torrent: offset,
                    length: file.length as u64,
                    skipped: is_padding,
                    is_padding,
                };
                offset += file.length as u64;
                file_region
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_incomplete_path_helpers_and_sync() {
        let dir = std::env::temp_dir().join(format!(
            "hydroxy_hot_part_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let f0 = dir.join("ep1.mkv");
        let f1 = dir.join("ep2.mkv");
        let f1_part = dir.join("ep2.mkv.hot_part");
        let f2 = dir.join("legacy.mkv");

        // f0 has a stale .hot_part on disk and its pieces are complete (piece 0)
        std::fs::write(dir.join("ep1.mkv.hot_part"), b"complete").unwrap();
        // f1 is incomplete and not on disk yet
        // f2 is an existing non-suffixed file on disk (backward compatibility)
        std::fs::write(&f2, b"existing").unwrap();

        let mut map = vec![
            FileRegion {
                path: f0.to_string_lossy().to_string(),
                offset_in_torrent: 0,
                length: 100,
                skipped: false,
                is_padding: false,
            },
            FileRegion {
                path: f1.to_string_lossy().to_string(),
                offset_in_torrent: 100,
                length: 100,
                skipped: false,
                is_padding: false,
            },
            FileRegion {
                path: f2.to_string_lossy().to_string(),
                offset_in_torrent: 200,
                length: 100,
                skipped: false,
                is_padding: false,
            },
        ];

        // Piece 0 complete, pieces 1 & 2 incomplete -> bitfield 0b1000_0000
        let bitfield = [0b1000_0000u8];
        FileRegion::sync_incomplete_paths(&mut map, &bitfield, 100);

        assert_eq!(map[0].path, f0.to_string_lossy());
        assert!(f0.exists());
        assert!(!dir.join("ep1.mkv.hot_part").exists());

        assert_eq!(map[1].path, f1_part.to_string_lossy());
        assert!(map[1].is_incomplete_path());
        assert_eq!(map[1].final_path(), f1.to_string_lossy());

        assert_eq!(map[2].path, f2.to_string_lossy());
        assert!(!map[2].is_incomplete_path());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
