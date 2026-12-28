// geo-ip database file : user-country.mmdb
// license : Open Data Commons Public Domain Dedication and License (PDDL) v1.0
// direct download link: https://github.com/sapics/ip-location-db/releases/download/latest/user-country.mmdb

// just like how we load web-ui at runtime from github/gitlab releases
// we will load geo-ip database similarly (at runtime)...

use std::{
    net::IpAddr,
    path::PathBuf,
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

use hydroxy_config::HydroxyConfig;
use hydroxy_storage_io::android_saf;
use maxminddb::Reader;
use serde::Deserialize;
use tracing::{info, warn};

const GEO_IP_DIR_NAME: &str = "geo_ip";
const GEO_IP_FILE_NAME: &str = "user-country.mmdb";
const GEO_IP_DOWNLOAD_URL: &str =
    "https://github.com/sapics/ip-location-db/releases/download/latest/user-country.mmdb";
const GEO_IP_REFRESH_INTERVAL: Duration = Duration::from_hours(24 * 30);
const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

static GEO_IP_READER: OnceLock<RwLock<Option<Reader<Vec<u8>>>>> = OnceLock::new();
static GEO_IP_INIT_STARTED: AtomicBool = AtomicBool::new(false);

#[derive(Deserialize)]
struct CountryRecord<'a> {
    #[serde(borrow)]
    country: Option<CountryInner<'a>>,
    #[serde(borrow)]
    country_code: Option<&'a str>,
}

#[derive(Deserialize)]
struct CountryInner<'a> {
    #[serde(borrow)]
    iso_code: Option<&'a str>,
}

fn reader_slot() -> &'static RwLock<Option<Reader<Vec<u8>>>> {
    GEO_IP_READER.get_or_init(|| RwLock::new(None))
}

fn install_reader(reader: Reader<Vec<u8>>) {
    if let Ok(mut guard) = reader_slot().write() {
        *guard = Some(reader);
    }
}

/// Looks up the ISO 3166-1 alpha-2 country code (e.g. `"NP" for Nepal`, `"JP" for Japan`, `"CN" for China`) for `ip`.
/// Returns `None` if the GeoIP database is not yet loaded or the IP has no country entry.
pub fn lookup_country_code(ip: IpAddr) -> Option<String> {
    let ip = ip.to_canonical();
    // filtering 127.0.0.1 & 0.0.0.0 for both IPv4/6 interface.
    if ip.is_loopback() || ip.is_unspecified() {
        return None;
    }

    let guard = reader_slot().read().ok()?;
    let reader = guard.as_ref()?;
    let lookup = reader.lookup(ip).ok()?;
    let record: CountryRecord<'_> = lookup.decode().ok()??;

    let code = record
        .country
        .and_then(|c| c.iso_code)
        .or(record.country_code)?;

    let trimmed = code.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_ascii_uppercase())
    }
}

/// Spawns a background task to load `HydroxyConfig::data_dir()/geoip/user-country.mmdb`,
/// downloading (or refreshing) it from GitHub Releases if missing or stale.
/// Works on Desktop (Linux/Flatpak/macOS/Windows) and Android (POSIX + SAF).
pub fn init_background() {
    if GEO_IP_INIT_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }

    tokio::spawn(async {
        ensure_geoip_loaded().await;
    });
}

async fn ensure_geoip_loaded() {
    let data_dir = match HydroxyConfig::data_dir() {
        Ok(dir) => dir,
        Err(e) => {
            warn!(target: "minor", "GeoIP: could not determine data directory: {}", e);
            return;
        }
    };

    let geoip_dir = data_dir.join(GEO_IP_DIR_NAME);
    let db_path = geoip_dir.join(GEO_IP_FILE_NAME);
    let is_saf = android_saf::is_saf_path_ref(&db_path);

    let mut needs_download = true;

    if is_saf {
        let db_str = db_path.to_string_lossy().to_string();
        let existing = tokio::task::spawn_blocking(move || -> Option<Vec<u8>> {
            if !android_saf::saf_exists(&db_str) {
                return None;
            }
            android_saf::saf_read_bytes(&db_str).ok()
        })
        .await
        .ok()
        .flatten();

        if let Some(bytes) = existing {
            match Reader::from_source(bytes) {
                Ok(reader) => {
                    install_reader(reader);
                    info!(target: "minor", "GeoIP database loaded from SAF ({})", db_path.display());
                    needs_download = false;
                }
                Err(e) => {
                    warn!(target: "minor", "GeoIP SAF database corrupted, will re-download: {}", e);
                }
            }
        }
    } else if let Ok(bytes) = tokio::fs::read(&db_path).await {
        match Reader::from_source(bytes) {
            Ok(reader) => {
                install_reader(reader);
                info!(target: "minor", "GeoIP database loaded from {}", db_path.display());

                let is_fresh = tokio::fs::metadata(&db_path)
                    .await
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|mtime| SystemTime::now().duration_since(mtime).ok())
                    .map(|age| age < GEO_IP_REFRESH_INTERVAL)
                    .unwrap_or(true);

                if is_fresh {
                    needs_download = false;
                }
            }
            Err(e) => {
                warn!(target: "minor", "GeoIP database at {} is invalid, will re-download: {}", db_path.display(), e);
            }
        }
    }

    if !needs_download {
        return;
    }

    let Some(bytes) = download_geo_ip_db().await else {
        return;
    };

    let reader = match Reader::from_source(bytes.clone()) {
        Ok(r) => r,
        Err(e) => {
            warn!(target: "minor", "Downloaded GeoIP database failed validation: {}", e);
            return;
        }
    };

    install_reader(reader);

    if let Err(e) = persist_geoip_db(&geoip_dir, &db_path, bytes, is_saf).await {
        warn!(target: "minor", "GeoIP loaded in memory, but failed to cache to {}: {}", db_path.display(), e);
    } else {
        info!(target: "major", "GeoIP database updated at {}", db_path.display());
    }
}

/// Builds a `rustls::ClientConfig` backed by Mozilla's `webpki-roots` so HTTPS
/// works on Android (where `rustls-platform-verifier` requires JNI setup) as well
/// as all desktop targets.
pub(crate) fn build_webpki_tls_config() -> rustls::ClientConfig {
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("valid default TLS protocol versions")
        .with_root_certificates(root_store)
        .with_no_client_auth()
}

// Download geo-ip db at runtime...
async fn download_geo_ip_db() -> Option<Vec<u8>> {
    let client = match reqwest::Client::builder()
        .tls_backend_preconfigured(build_webpki_tls_config())
        .user_agent(format!("hydroxy_engine/{}", ENGINE_VERSION))
        .timeout(Duration::from_secs(60))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            warn!(target: "minor", "GeoIP: failed to build HTTP client: {}", e);
            return None;
        }
    };

    info!(target: "minor", "Downloading GeoIP database from {}", GEO_IP_DOWNLOAD_URL);
    match client.get(GEO_IP_DOWNLOAD_URL).send().await {
        Ok(resp) if resp.status().is_success() => match resp.bytes().await {
            Ok(b) if !b.is_empty() => Some(b.to_vec()),
            Ok(_) => {
                warn!(target: "minor", "GeoIP: downloaded empty database");
                None
            }
            Err(e) => {
                warn!(target: "minor", "GeoIP: failed reading response body: {}", e);
                None
            }
        },
        Ok(resp) => {
            warn!(target: "minor", "GeoIP: download returned HTTP {}", resp.status());
            None
        }
        Err(e) => {
            warn!(target: "minor", "GeoIP: download failed: {}", e);
            None
        }
    }
}

async fn persist_geoip_db(
    geoip_dir: &PathBuf,
    db_path: &PathBuf,
    bytes: Vec<u8>,
    is_saf: bool,
) -> std::io::Result<()> {
    if is_saf {
        let dir_str = geoip_dir.to_string_lossy().to_string();
        let file_str = db_path.to_string_lossy().to_string();
        tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            android_saf::saf_mkdirs(&dir_str)?;
            android_saf::saf_write_bytes(&file_str, &bytes)?;
            Ok(())
        })
        .await
        .map_err(|e| std::io::Error::other(e.to_string()))??;
        return Ok(());
    }

    tokio::fs::create_dir_all(geoip_dir).await?;
    let tmp_path = geoip_dir.join(format!(".{}.tmp", GEO_IP_FILE_NAME));
    tokio::fs::write(&tmp_path, &bytes).await?;
    tokio::fs::rename(&tmp_path, db_path).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn test_lookup_returns_none_for_loopback_and_unspecified() {
        assert_eq!(lookup_country_code(IpAddr::V4(Ipv4Addr::LOCALHOST)), None);
        assert_eq!(lookup_country_code(IpAddr::V4(Ipv4Addr::UNSPECIFIED)), None);
        assert_eq!(lookup_country_code(IpAddr::V6(Ipv6Addr::LOCALHOST)), None);
    }
}
