use std::io::{Read, Seek, SeekFrom, Write};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::{android_saf, errors::StorageIOError, file_region::FileRegion, parts_file::PartsFile};

pub struct PieceIO {
    pub file_map: Vec<FileRegion>,
    pub piece_index: u32,
    pub piece_length: u32,
    pub data: Vec<u8>,
}

impl PieceIO {
    pub async fn write_to_disk(self) -> Result<(), StorageIOError> {
        Self::write_piece_to_disk(
            &self.file_map,
            self.piece_index,
            self.piece_length,
            &self.data,
        )
        .await
    }

    pub async fn write_piece_to_disk(
        file_map: &[FileRegion],
        piece_index: u32,
        piece_length: u32,
        data: &[u8],
    ) -> Result<(), StorageIOError> {
        Self::write_piece_to_disk_with_parts(file_map, piece_index, piece_length, data, None).await
    }

    pub async fn write_piece_to_disk_with_parts(
        file_map: &[FileRegion],
        piece_index: u32,
        piece_length: u32,
        data: &[u8],
        parts_file: Option<&PartsFile>,
    ) -> Result<(), StorageIOError> {
        let piece_start = piece_index as u64 * piece_length as u64;
        let piece_end = piece_start + data.len() as u64;
        let mut had_skipped_overlap = false;

        for region in file_map {
            let region_end = region.offset_in_torrent + region.length;

            // skipping files that doesn't overlap with this piece
            if piece_start >= region_end || piece_end <= region.offset_in_torrent {
                continue;
            }

            // BEP 0047 padding files are virtual zero bytes: never write to disk or `.parts`.
            if region.is_padding {
                continue;
            }

            // Never create skipped files or their parent folders on disk; keep
            // boundary bytes in `.parts` instead.
            if region.skipped {
                had_skipped_overlap = true;
                continue;
            }

            let overlap_start = piece_start.max(region.offset_in_torrent);
            let overlap_end = piece_end.min(region_end);

            let data_offset = (overlap_start - piece_start) as usize;
            let data_slice =
                &data[data_offset..data_offset + (overlap_end - overlap_start) as usize];
            let file_offset = overlap_start - region.offset_in_torrent;

            if android_saf::is_saf_path(&region.path) {
                let saf_path = region.path.clone();
                let chunk = data_slice.to_vec();
                let write_res = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                    let mut file = android_saf::open_saf_file(&saf_path, true, true)?;
                    file.seek(SeekFrom::Start(file_offset))?;
                    file.write_all(&chunk)?;
                    Ok(())
                })
                .await
                .map_err(|e| std::io::Error::other(e.to_string()))?;
                write_res?;
                continue;
            }

            // creating parent dirs if not exists.
            let path = std::path::Path::new(&region.path);
            if let Some(parent) = path.parent() {
                if !parent.exists() {
                    tokio::fs::create_dir_all(parent).await?;
                }
            }

            let mut file = tokio::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .open(path)
                .await?;

            file.seek(SeekFrom::Start(file_offset)).await?;
            file.write_all(data_slice).await?;
        }

        if had_skipped_overlap {
            if let Some(parts) = parts_file {
                parts.put_piece(piece_index, data.to_vec()).await?;
            }
        }

        Ok(())
    }

    /// Reads only a specific `[begin .. begin + length]` sub-block of a piece from disk,
    /// avoiding allocating and reading the entire multi-MB piece for each 16KB peer upload request.
    pub async fn read_block_from_disk(
        file_map: &[FileRegion],
        piece_index: u32,
        begin: u32,
        length: u32,
        piece_length: u32,
        total_torrent_size: u64,
    ) -> Result<Option<Vec<u8>>, StorageIOError> {
        Self::read_block_from_disk_with_parts(
            file_map,
            piece_index,
            begin,
            length,
            piece_length,
            total_torrent_size,
            None,
        )
        .await
    }

    pub async fn read_block_from_disk_with_parts(
        file_map: &[FileRegion],
        piece_index: u32,
        begin: u32,
        length: u32,
        piece_length: u32,
        total_torrent_size: u64,
        parts_file: Option<&PartsFile>,
    ) -> Result<Option<Vec<u8>>, StorageIOError> {
        if length == 0 {
            return Ok(None);
        }

        let piece_start = piece_index as u64 * piece_length as u64;
        if piece_start >= total_torrent_size {
            return Ok(None);
        }

        let piece_size = (piece_length as u64).min(total_torrent_size - piece_start);
        let block_end_in_piece = (begin as u64).saturating_add(length as u64);
        if block_end_in_piece > piece_size {
            return Ok(None);
        }

        let block_start = piece_start + begin as u64;
        let block_end = block_start + length as u64;
        let mut block_buffer = vec![0u8; length as usize];

        for region in file_map {
            let region_end = region.offset_in_torrent + region.length;
            if block_start >= region_end || block_end <= region.offset_in_torrent {
                continue;
            }

            let path = std::path::Path::new(&region.path);
            let overlap_start = block_start.max(region.offset_in_torrent);
            let overlap_end = block_end.min(region_end);
            let overlap_len = (overlap_end - overlap_start) as usize;
            let data_offset = (overlap_start - block_start) as usize;
            let file_offset = overlap_start - region.offset_in_torrent;
            let piece_offset = (overlap_start - piece_start) as usize;

            // BEP 0047 padding files are virtual all-zero bytes (`block_buffer` is already zeroed).
            if region.is_padding {
                continue;
            }

            if region.skipped {
                if let Some(parts) = parts_file {
                    if let Some(chunk) = parts
                        .get_piece_slice(piece_index, piece_offset, overlap_len)
                        .await
                    {
                        block_buffer[data_offset..data_offset + overlap_len]
                            .copy_from_slice(&chunk);
                        continue;
                    }
                }
                return Ok(None);
            }

            if android_saf::is_saf_path(&region.path) {
                let saf_path = region.path.clone();
                let read_res = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
                    let mut file = android_saf::open_saf_file(&saf_path, false, false)?;
                    file.seek(SeekFrom::Start(file_offset))?;
                    let mut chunk = vec![0u8; overlap_len];
                    file.read_exact(&mut chunk)?;
                    Ok(chunk)
                })
                .await;

                match read_res {
                    Ok(Ok(chunk)) => {
                        block_buffer[data_offset..data_offset + overlap_len]
                            .copy_from_slice(&chunk);
                        continue;
                    }
                    _ => return Ok(None),
                }
            }

            let mut file = match tokio::fs::File::open(path).await {
                Ok(f) => f,
                Err(_) => return Ok(None),
            };

            if file.seek(SeekFrom::Start(file_offset)).await.is_err() {
                return Ok(None);
            }

            if file
                .read_exact(&mut block_buffer[data_offset..data_offset + overlap_len])
                .await
                .is_err()
            {
                return Ok(None);
            }
        }

        Ok(Some(block_buffer))
    }

    pub async fn read_piece_from_disk(
        file_map: &[FileRegion],
        piece_index: u32,
        piece_length: u32,
        total_torrent_size: u64,
    ) -> Result<Option<Vec<u8>>, StorageIOError> {
        Self::read_piece_from_disk_with_parts(
            file_map,
            piece_index,
            piece_length,
            total_torrent_size,
            None,
        )
        .await
    }

    pub async fn read_piece_from_disk_with_parts(
        file_map: &[FileRegion],
        piece_index: u32,
        piece_length: u32,
        total_torrent_size: u64,
        parts_file: Option<&PartsFile>,
    ) -> Result<Option<Vec<u8>>, StorageIOError> {
        let piece_start = piece_index as u64 * piece_length as u64;
        if piece_start >= total_torrent_size {
            return Ok(None);
        }

        let piece_size = (piece_length as u64).min(total_torrent_size - piece_start) as usize;
        Self::read_block_from_disk_with_parts(
            file_map,
            piece_index,
            0,
            piece_size as u32,
            piece_length,
            total_torrent_size,
            parts_file,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_write_piece_and_read_block_across_files() {
        let temp_dir = std::env::temp_dir().join(format!(
            "hydroxy_piece_io_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let f1 = temp_dir.join("file1.bin");
        let f2 = temp_dir.join("file2.bin");

        let file_map = vec![
            FileRegion {
                path: f1.to_string_lossy().to_string(),
                offset_in_torrent: 0,
                length: 10,
                skipped: false,
                is_padding: false,
            },
            FileRegion {
                path: f2.to_string_lossy().to_string(),
                offset_in_torrent: 10,
                length: 10,
                skipped: false,
                is_padding: false,
            },
        ];

        let piece_data: Vec<u8> = (0..16u8).collect();
        PieceIO::write_piece_to_disk(&file_map, 0, 16, &piece_data)
            .await
            .unwrap();

        // Read a 6-byte block spanning the boundary between file1 and file2 (offset 8..14)
        let block = PieceIO::read_block_from_disk(&file_map, 0, 8, 6, 16, 20)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(block, vec![8, 9, 10, 11, 12, 13]);

        // Out-of-bounds block request should return None safely without allocating
        let oob = PieceIO::read_block_from_disk(&file_map, 0, 12, 8, 16, 20)
            .await
            .unwrap();
        assert!(oob.is_none());

        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }

    #[tokio::test]
    async fn test_skipped_folder_not_created_and_boundary_reads_from_parts() {
        let temp_dir = std::env::temp_dir().join(format!(
            "hydroxy_piece_io_parts_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let wanted_dir = temp_dir.join("WantedFolder");
        let skipped_dir = temp_dir.join("SkippedFolder");
        let f1 = wanted_dir.join("wanted.bin");
        let f2 = skipped_dir.join("skipped.bin");
        let parts_path = temp_dir.join("test.parts");
        let parts = PartsFile::load(parts_path.clone()).await;

        let file_map = vec![
            FileRegion {
                path: f1.to_string_lossy().to_string(),
                offset_in_torrent: 0,
                length: 10,
                skipped: false,
                is_padding: false,
            },
            FileRegion {
                path: f2.to_string_lossy().to_string(),
                offset_in_torrent: 10,
                length: 10,
                skipped: true,
                is_padding: false,
            },
        ];

        let piece_data: Vec<u8> = (0..16u8).collect();
        PieceIO::write_piece_to_disk_with_parts(&file_map, 0, 16, &piece_data, Some(&parts))
            .await
            .unwrap();

        // Wanted file is created, skipped folder/file is NEVER created on disk!
        assert!(f1.exists());
        assert!(!skipped_dir.exists());
        assert!(!f2.exists());
        assert!(parts_path.exists());

        // Reading full boundary piece reconstructs all 16 bytes for SHA-1 recheck & seeding
        let reconstructed =
            PieceIO::read_piece_from_disk_with_parts(&file_map, 0, 16, 20, Some(&parts))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(reconstructed, piece_data);

        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }

    #[tokio::test]
    async fn test_padding_file_virtual_zeroes_never_written_to_disk() {
        let temp_dir = std::env::temp_dir().join(format!(
            "hydroxy_piece_io_pad_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let real_file = temp_dir.join("video.mkv");
        let pad_dir = temp_dir.join(".pad");
        let pad_file = pad_dir.join("6");
        let parts_path = temp_dir.join(".test.parts");
        let parts = PartsFile::load(parts_path.clone()).await;

        let file_map = vec![
            FileRegion {
                path: real_file.to_string_lossy().to_string(),
                offset_in_torrent: 0,
                length: 10,
                skipped: false,
                is_padding: false,
            },
            FileRegion {
                path: pad_file.to_string_lossy().to_string(),
                offset_in_torrent: 10,
                length: 6,
                skipped: true,
                is_padding: true,
            },
        ];

        let mut piece_data = vec![0u8; 16];
        for i in 0..10 {
            piece_data[i] = (i + 1) as u8;
        }
        PieceIO::write_piece_to_disk_with_parts(&file_map, 0, 16, &piece_data, Some(&parts))
            .await
            .unwrap();

        assert!(real_file.exists());
        assert!(!pad_dir.exists());
        assert!(!pad_file.exists());
        // Padding files should not even trigger `.parts` creation!
        assert!(!parts_path.exists());

        let reconstructed =
            PieceIO::read_piece_from_disk_with_parts(&file_map, 0, 16, 16, Some(&parts))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(reconstructed, piece_data);

        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }
}
