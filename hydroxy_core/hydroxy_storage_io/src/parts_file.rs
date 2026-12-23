use std::collections::BTreeMap;
use std::path::PathBuf;

use tokio::sync::RwLock;

use crate::android_saf;
use crate::errors::StorageIOError;

const PARTS_MAGIC: &[u8; 4] = b"HPRT"; // "Hydroxy PaRTs"
const PARTS_VERSION: u8 = 1;

/// Stores full piece bytes for boundary pieces that overlap both wanted and
/// skipped (`priority == 0`) files, so skipped files/folders are never created
/// on disk while SHA-1 verification (recheck) and seeding remain intact.
pub struct PartsFile {
    path: RwLock<PathBuf>,
    pieces: RwLock<BTreeMap<u32, Vec<u8>>>,
}

impl PartsFile {
    pub async fn load(path: PathBuf) -> Self {
        let raw = if android_saf::is_saf_path_ref(&path) {
            let p = path.to_string_lossy().to_string();
            tokio::task::spawn_blocking(move || {
                if !android_saf::saf_exists(&p) {
                    return None;
                }
                android_saf::saf_read_bytes(&p).ok()
            })
            .await
            .ok()
            .flatten()
        } else {
            tokio::fs::read(&path).await.ok()
        };

        let pieces = raw
            .and_then(|bytes| Self::decode(&bytes))
            .unwrap_or_default();

        Self {
            path: RwLock::new(path),
            pieces: RwLock::new(pieces),
        }
    }

    /// Updates the backing file path after the torrent folder moves (e.g. from `temp_dir` to `final_dir`).
    pub async fn set_path(&self, new_path: PathBuf) {
        let mut guard = self.path.write().await;
        *guard = new_path;
    }

    pub async fn put_piece(&self, piece_index: u32, data: Vec<u8>) -> Result<(), StorageIOError> {
        let encoded = {
            let mut guard = self.pieces.write().await;
            guard.insert(piece_index, data);
            Self::encode(&guard)
        };
        self.persist_bytes(encoded).await
    }

    pub async fn get_piece_slice(
        &self,
        piece_index: u32,
        start: usize,
        len: usize,
    ) -> Option<Vec<u8>> {
        let guard = self.pieces.read().await;
        let piece = guard.get(&piece_index)?;
        let end = start.checked_add(len)?;
        if end <= piece.len() {
            Some(piece[start..end].to_vec())
        } else {
            None
        }
    }

    pub async fn all_pieces(&self) -> Vec<(u32, Vec<u8>)> {
        let guard = self.pieces.read().await;
        guard.iter().map(|(&k, v)| (k, v.clone())).collect()
    }

    pub async fn remove_pieces(&self, piece_indices: &[u32]) -> Result<(), StorageIOError> {
        if piece_indices.is_empty() {
            return Ok(());
        }
        let encoded_opt = {
            let mut guard = self.pieces.write().await;
            let mut changed = false;
            for idx in piece_indices {
                if guard.remove(idx).is_some() {
                    changed = true;
                }
            }
            if !changed {
                return Ok(());
            }
            if guard.is_empty() {
                None
            } else {
                Some(Self::encode(&guard))
            }
        };

        match encoded_opt {
            Some(encoded) => self.persist_bytes(encoded).await,
            None => self.delete_file().await,
        }
    }

    async fn persist_bytes(&self, bytes: Vec<u8>) -> Result<(), StorageIOError> {
        let path = self.path.read().await.clone();
        if android_saf::is_saf_path_ref(&path) {
            let file_str = path.to_string_lossy().to_string();
            let parent_str = path.parent().map(|p| p.to_string_lossy().to_string());
            let res = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                if let Some(dir) = parent_str {
                    android_saf::saf_mkdirs(&dir)?;
                }
                android_saf::saf_write_bytes(&file_str, &bytes)?;
                Ok(())
            })
            .await
            .map_err(|e| std::io::Error::other(e.to_string()))?;
            res?;
            return Ok(());
        }

        if let Some(parent) = path.parent() {
            if !parent.exists() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }
        let tmp_path = path.with_extension("parts.tmp");
        tokio::fs::write(&tmp_path, &bytes).await?;
        tokio::fs::rename(&tmp_path, &path).await?;
        Ok(())
    }

    async fn delete_file(&self) -> Result<(), StorageIOError> {
        let path = self.path.read().await.clone();
        if android_saf::is_saf_path_ref(&path) {
            let p = path.to_string_lossy().to_string();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = android_saf::saf_delete(&p);
            })
            .await;
            return Ok(());
        }
        if path.exists() {
            let _ = tokio::fs::remove_file(&path).await;
        }
        Ok(())
    }

    fn encode(map: &BTreeMap<u32, Vec<u8>>) -> Vec<u8> {
        let total_payload: usize = map.values().map(|v| 8 + v.len()).sum();
        let mut out = Vec::with_capacity(9 + total_payload);
        out.extend_from_slice(PARTS_MAGIC);
        out.push(PARTS_VERSION);
        out.extend_from_slice(&(map.len() as u32).to_be_bytes());
        for (&idx, data) in map {
            out.extend_from_slice(&idx.to_be_bytes());
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    fn decode(bytes: &[u8]) -> Option<BTreeMap<u32, Vec<u8>>> {
        if bytes.len() < 9 || &bytes[0..4] != PARTS_MAGIC || bytes[4] != PARTS_VERSION {
            return None;
        }
        let count = u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]) as usize;
        let mut pos = 9usize;
        let mut map = BTreeMap::new();
        for _ in 0..count {
            if pos + 8 > bytes.len() {
                return None;
            }
            let idx =
                u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]);
            let len = u32::from_be_bytes([
                bytes[pos + 4],
                bytes[pos + 5],
                bytes[pos + 6],
                bytes[pos + 7],
            ]) as usize;
            pos += 8;
            if pos + len > bytes.len() {
                return None;
            }
            map.insert(idx, bytes[pos..pos + len].to_vec());
            pos += len;
        }
        Some(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_parts_file_roundtrip_and_cleanup() {
        let dir = std::env::temp_dir().join(format!(
            "hydroxy_parts_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("abcd.parts");
        let pf = PartsFile::load(path.clone()).await;

        pf.put_piece(3, vec![1, 2, 3, 4, 5, 6]).await.unwrap();
        pf.put_piece(7, vec![9, 8, 7]).await.unwrap();
        assert!(path.exists());

        let reloaded = PartsFile::load(path.clone()).await;
        assert_eq!(reloaded.get_piece_slice(3, 2, 3).await, Some(vec![3, 4, 5]));
        assert_eq!(reloaded.get_piece_slice(7, 0, 3).await, Some(vec![9, 8, 7]));
        assert_eq!(reloaded.get_piece_slice(99, 0, 1).await, None);

        reloaded.remove_pieces(&[3, 7]).await.unwrap();
        assert!(!path.exists());

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
