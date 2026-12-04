use std::{path::PathBuf, sync::Arc, time::Duration};

use flutter_rust_bridge::frb;
use hydroxy_config::HydroxyConfig;
use hydroxy_engine::{
    HydroxyEngine, control::TorrentControlRegistry, stats::stats_registry::StatsRegistry,
};
use hydroxy_storage_io::android_saf;
use tracing::{info, warn};

use crate::{
    logging::{RotatingLogWriter, SplitLogMakeWriter},
    runtime::{EngineRuntimeState, get_engine_state, is_initialized, set_engine_state},
};

#[frb(init)]
pub fn init_app() {
    // Prevent `anyhow` from capturing a native stack backtrace on every normal
    // BitTorrent peer handshake/connection error.
    // On Linux, `libflutter_linux_gtk.so` exports LLVM libunwind's `_Unwind_GetIP`
    // globally while Rust's `std::backtrace` calls `libgcc_s.so.1`'s `_Unwind_Backtrace`,
    // causing an ABI mismatch SIGSEGV inside `unw_get_reg` whenever `Backtrace::capture()` runs.
    unsafe {
        std::env::set_var("RUST_LIB_BACKTRACE", "0");
    }

    #[cfg(target_os = "linux")]
    {
        unsafe {
            std::env::set_var("RUST_BACKTRACE", "0");
        }
        std::panic::set_hook(Box::new(|info| {
            eprintln!("Hydroxide Rust panic: {info}");
        }));
    }

    #[cfg(not(target_os = "linux"))]
    {
        flutter_rust_bridge::setup_default_user_utils();
    }
}

#[frb(sync)]
pub fn is_engine_running() -> bool {
    is_initialized()
}

pub fn start_hydroxide_engine(
    fallback_root_dir: Option<String>,
    default_download_dir: Option<String>,
) -> Result<(), String> {
    if is_initialized() {
        return Ok(());
    }

    let root_path = fallback_root_dir
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let dl_path = default_download_dir
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);

    let config = HydroxyConfig::init_standalone(root_path, dl_path).map_err(|e| e.to_string())?;

    let major_file = HydroxyConfig::log_file_path()
        .ok()
        .and_then(|p| RotatingLogWriter::open(&p).ok());
    let split_writer = SplitLogMakeWriter { major_file };
    let _ = tracing_subscriber::fmt()
        .with_writer(split_writer)
        .with_target(false)
        .with_ansi(false)
        .try_init();

    info!(target: "major", "Hydroxide Standalone Client Initialized...");
    if let Ok(cfg_path) = HydroxyConfig::config_file_path() {
        info!(target: "major", "Config File: {}", cfg_path.display());
    }
    info!(
        target: "major",
        "Peer Listen Port: {}",
        config.network_config.listen_port
    );

    for storage in &config.storage_config {
        if android_saf::is_saf_path(&storage.watch_directory) {
            let _ = android_saf::saf_mkdirs(&storage.watch_directory);
        } else {
            let _ = std::fs::create_dir_all(&storage.watch_directory);
        }
        if android_saf::is_saf_path(&storage.download_directory) {
            let _ = android_saf::saf_mkdirs(&storage.download_directory);
        } else {
            let _ = std::fs::create_dir_all(&storage.download_directory);
        }
        if let Some(ref temp_dir) = storage.temp_directory
            && !temp_dir.trim().is_empty()
        {
            if android_saf::is_saf_path(temp_dir) {
                let _ = android_saf::saf_mkdirs(temp_dir);
            } else {
                let _ = std::fs::create_dir_all(temp_dir);
            }
        }
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .max_blocking_threads(24)
        .thread_keep_alive(Duration::from_secs(10))
        .enable_all()
        .build()
        .map_err(|e| format!("Failed to initialize Tokio runtime: {e}"))?;

    let stats_registry = Arc::new(StatsRegistry::new());
    let control_registry = Arc::new(TorrentControlRegistry::new());

    let engine_stats = Arc::clone(&stats_registry);
    let engine_controls = Arc::clone(&control_registry);
    runtime.spawn(async move {
        if let Err(e) = HydroxyEngine::start(engine_stats, engine_controls).await {
            warn!(target: "major", "Engine error -> {}", e);
        }
    });

    set_engine_state(EngineRuntimeState {
        stats: stats_registry,
        controls: control_registry,
        runtime,
    });

    Ok(())
}

pub fn shutdown_hydroxide_engine() -> bool {
    let Some(state) = get_engine_state() else {
        return true;
    };
    state.runtime.block_on(async {
        let pending = state
            .controls
            .shutdown_and_wait(Duration::from_secs(10))
            .await;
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
