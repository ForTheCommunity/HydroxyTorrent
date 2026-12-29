use std::io::Cursor;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use hydroxy_config::HydroxyConfig;
use tar::Archive;
use tracing::{info, warn};

const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Ensures the Hydroxy RC Web UI bundle (`index.html` + assets) is present in
/// `HydroxyConfig::data_dir()/web_ui`. If missing, downloads the matching
/// release archive from GitHub Releases and safely extracts it.
pub async fn ensure_web_ui_installed() {
    // In local development, server.rs serves directly from the local web build dir.
    if Path::new("target/hydroxy_rc_web_ui/index.html").exists()
        || Path::new("hydroxy_controllers/hydroxy_rc/build/web/index.html").exists()
    {
        return;
    }

    let data_dir = match HydroxyConfig::data_dir() {
        Ok(dir) => dir,
        Err(e) => {
            warn!(target: "major", "Could not determine data directory for Web UI: {}", e);
            return;
        }
    };

    let web_ui_dir = data_dir.join("web_ui");
    if web_ui_dir.join("index.html").exists() {
        return;
    }

    let archive_name = "hydroxy_rc_web_ui.tar.gz";
    let url = format!(
        "https://github.com/ForTheCommunity/Hydroxy_Torrent/releases/download/v{}/{}",
        DAEMON_VERSION, archive_name
    );

    info!(
        target: "major",
        "Web UI is enabled but '{}' is missing. Downloading {}...",
        web_ui_dir.join("index.html").display(),
        archive_name
    );

    let client = match reqwest::Client::builder()
        .user_agent(format!("hydroxy_daemon/{}", DAEMON_VERSION))
        .timeout(Duration::from_secs(120))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            warn!(target: "major", "Failed to build HTTP client for Web UI download: {}", e);
            return;
        }
    };

    info!(target: "major", "Fetching Web UI from {}", url);
    let archive_bytes = match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => match resp.bytes().await {
            Ok(bytes) if !bytes.is_empty() => Some(bytes),
            Ok(_) => {
                warn!(target: "major", "Downloaded empty Web UI archive from {}", url);
                None
            }
            Err(e) => {
                warn!(target: "major", "Failed reading Web UI response from {}: {}", url, e);
                None
            }
        },
        Ok(resp) => {
            warn!(
                target: "major",
                "Web UI download from {} returned HTTP {}",
                url,
                resp.status()
            );
            None
        }
        Err(e) => {
            warn!(target: "major", "Failed downloading Web UI from {}: {}", url, e);
            None
        }
    };

    let Some(bytes) = archive_bytes else {
        warn!(
            target: "major",
            "Could not auto-download Web UI. Download '{}' manually and extract it into '{}'.",
            archive_name,
            web_ui_dir.display()
        );
        return;
    };

    let target_dir = web_ui_dir.clone();
    let extract_result =
        tokio::task::spawn_blocking(move || extract_tar_gz_safely(&bytes, &target_dir)).await;

    match extract_result {
        Ok(Ok(())) if web_ui_dir.join("index.html").exists() => {
            info!(
                target: "major",
                "Web UI installed successfully into '{}'.",
                web_ui_dir.display()
            );
        }
        Ok(Ok(())) => {
            warn!(
                target: "major",
                "Web UI archive extracted into '{}', but index.html was not found.",
                web_ui_dir.display()
            );
        }
        Ok(Err(e)) => {
            warn!(
                target: "major",
                "Failed to extract Web UI archive into '{}': {}",
                web_ui_dir.display(),
                e
            );
        }
        Err(e) => {
            warn!(target: "major", "Web UI extraction task panicked: {}", e);
        }
    }
}

/// Safely extracts a `.tar.gz` byte slice into `dest_dir`, rejecting any path
/// traversal components or symlinks that could escape `dest_dir`.
fn extract_tar_gz_safely(bytes: &[u8], dest_dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest_dir)?;

    let gz = GzDecoder::new(Cursor::new(bytes));
    let mut archive = Archive::new(gz);

    for entry_res in archive.entries()? {
        let mut entry = entry_res?;
        let entry_type = entry.header().entry_type();

        // Only allow regular files and directories
        if !entry_type.is_file() && !entry_type.is_dir() {
            continue;
        }

        let rel_path = entry.path()?.into_owned();
        let mut clean_path = PathBuf::new();
        for comp in rel_path.components() {
            match comp {
                Component::Normal(part) => clean_path.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("Unsafe path in Web UI archive: {}", rel_path.display()),
                    ));
                }
            }
        }

        if clean_path.as_os_str().is_empty() {
            continue;
        }

        let out_path = dest_dir.join(&clean_path);
        if entry_type.is_dir() {
            std::fs::create_dir_all(&out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            entry.unpack(&out_path)?;
        }
    }

    Ok(())
}
