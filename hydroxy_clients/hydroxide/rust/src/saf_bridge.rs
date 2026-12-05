// hydroxy_storage_io can only write to an already-open file descriptor.
// it cannot open SD Card files by itself on Android,
// so saf_bridge.rs is the bridge that asks Android/Kotlin to open
// the file and hand the unlocked file descriptor back to Rust.
//
// # Right now ("All Files Access") :
//   a. Internal Storage (/storage/emulated/0/Hydroxy Torrent):
//      SAF is NOT needed. Once "All Files Access"
//      (MANAGE_EXTERNAL_STORAGE on Android 11+, or WRITE_EXTERNAL_STORAGE on Android 6–10)
//      is granted, Rust writes directly with normal std::fs / tokio::fs — zero SAF bridge involved.
//
//   b. Removable SD Card (/storage/34A2-10F6/Hydroxy Torrent):
//      SAF IS needed on Android 7–10 and many OEM ROMs,
//      because Android's kernel blocks direct
//      std::fs writes to /storage/<UUID>/ even when
//      storage permissions are granted.
//
//      On Android 11+ (API 30+), it works like this:
//          • With MANAGE_EXTERNAL_STORAGE ("All Files Access") granted:
//          • Android 11+ replaced sdcardfs with FUSE and normally allows direct
//            POSIX (std::fs) writes to the SD card root (/storage/<UUID>/Hydroxy Torrent)
//            — so SAF is not needed on most Android 11+ phones.
//          • However, some OEM ROMs (certain MIUI/ColorOS/Samsung builds) still restrict
//            direct SD card root writes, and without MANAGE_EXTERNAL_STORAGE
//             (e.g., Play Store) Android 11+ requires SAF for both Internal Storage and SD Card.
//
//   • How our implementation handles Android 11+ automatically:
//       • In Hydroxy_Torrent/hydroxy_clients/hydroxide/android/app/src/main/kotlin/io/gitlab/ForTheCommunity/hydroxy_torrent/MainActivity.kt
// 	        getStorageRoots() runs a quick write test (canWriteToDir) on /storage/<UUID>/Hydroxy Torrent:
// 	     • If it succeeds (most Android 11+ phones) → Hydroxide uses fast direct std::fs on the SD card
// 		  (no SAF overhead).
// 	     • If it fails (Android 7–10 or restricted OEMs) → Hydroxide automatically falls back to the SAF
// 	        folder picker, so it still works everywhere.

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hydroxy_storage_io::android_saf::{SAFDirEntry, SAFFileOpener, register_saf_file_opener};

use dashmap::DashMap;

use crate::{
    api::types::{FrbSafDirEntry, FrbSafRequest},
    frb_generated::StreamSink,
};

pub struct SafBridgeResponse {
    pub fd: i32,
    pub bool_result: bool,
    pub entries: Vec<FrbSafDirEntry>,
    pub error: Option<String>,
}

struct SafBridgeState {
    sink: Mutex<Option<StreamSink<FrbSafRequest>>>,
    pending: DashMap<u64, std::sync::mpsc::SyncSender<SafBridgeResponse>>,
    next_id: AtomicU64,
}

static SAF_BRIDGE: OnceLock<SafBridgeState> = OnceLock::new();

fn saf_bridge() -> &'static SafBridgeState {
    SAF_BRIDGE.get_or_init(|| SafBridgeState {
        sink: Mutex::new(None),
        pending: DashMap::new(),
        next_id: AtomicU64::new(1),
    })
}

fn dispatch_saf_request(
    op: &str,
    relative_path: &str,
    write: bool,
    create: bool,
    truncate: bool,
) -> std::io::Result<SafBridgeResponse> {
    let bridge = saf_bridge();
    let req_id = bridge.next_id.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    bridge.pending.insert(req_id, tx);

    let sent = {
        let guard = bridge
            .sink
            .lock()
            .map_err(|_| std::io::Error::other("SAF bridge mutex poisoned"))?;
        if let Some(ref sink) = *guard {
            sink.add(FrbSafRequest {
                request_id: req_id,
                op: op.to_string(),
                relative_path: relative_path.to_string(),
                write,
                create,
                truncate,
            })
            .is_ok()
        } else {
            false
        }
    };

    if !sent {
        bridge.pending.remove(&req_id);
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotConnected,
            "Android SAF bridge stream is not connected",
        ));
    }

    let resp = rx.recv_timeout(Duration::from_secs(20)).map_err(|_| {
        bridge.pending.remove(&req_id);
        std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("Timed out executing SAF '{op}' on '{relative_path}'"),
        )
    })?;

    if let Some(ref msg) = resp.error {
        if !msg.trim().is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                msg.clone(),
            ));
        }
    }

    Ok(resp)
}

struct BridgeSafFileOpener;

impl SAFFileOpener for BridgeSafFileOpener {
    fn open_file(
        &self,
        relative_path: &str,
        write: bool,
        create: bool,
        truncate: bool,
    ) -> std::io::Result<std::fs::File> {
        #[cfg(unix)]
        {
            use std::os::fd::FromRawFd;

            let resp = dispatch_saf_request("open", relative_path, write, create, truncate)?;
            if resp.fd >= 0 {
                // SAFETY: Ownership of the detached Unix file descriptor was
                // transferred to Rust via Android's ParcelFileDescriptor.detachFd().
                Ok(unsafe { std::fs::File::from_raw_fd(resp.fd) })
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("Invalid SAF file descriptor for '{relative_path}'"),
                ))
            }
        }

        #[cfg(not(unix))]
        {
            let _ = (relative_path, write, create, truncate);
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "SAF file opener is only supported on Unix/Android platforms",
            ))
        }
    }

    fn exists(&self, relative_path: &str) -> std::io::Result<bool> {
        let resp = dispatch_saf_request("exists", relative_path, false, false, false)?;
        Ok(resp.bool_result)
    }

    fn mkdirs(&self, relative_path: &str) -> std::io::Result<()> {
        let _ = dispatch_saf_request("mkdirs", relative_path, true, true, false)?;
        Ok(())
    }

    fn list_dir(&self, relative_path: &str) -> std::io::Result<Vec<SAFDirEntry>> {
        let resp = dispatch_saf_request("list_dir", relative_path, false, false, false)?;
        Ok(resp
            .entries
            .into_iter()
            .map(|e| SAFDirEntry {
                name: e.name,
                is_dir: e.is_dir,
            })
            .collect())
    }

    fn delete(&self, relative_path: &str) -> std::io::Result<bool> {
        let resp = dispatch_saf_request("delete", relative_path, true, false, false)?;
        Ok(resp.bool_result)
    }
}

pub fn register_sink(sink: StreamSink<FrbSafRequest>) {
    let bridge = saf_bridge();
    if let Ok(mut guard) = bridge.sink.lock() {
        *guard = Some(sink);
    }
    register_saf_file_opener(Arc::new(BridgeSafFileOpener));
}

pub fn complete_pending(request_id: u64, response: SafBridgeResponse) {
    let bridge = saf_bridge();
    if let Some((_, tx)) = bridge.pending.remove(&request_id) {
        let _ = tx.send(response);
    }
}
