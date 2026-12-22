// geo-ip database file : user-country.mmdb
// license : Open Data Commons Public Domain Dedication and License (PDDL) v1.0
// direct download link: https://github.com/sapics/ip-location-db/releases/download/latest/user-country.mmdb

// just like how we load web-ui at runtime from github/gitlab releases
// we will load geo-ip database similarly (at runtime)...

use std::{
    sync::{OnceLock, RwLock, atomic::AtomicBool},
    time::Duration,
};

use maxminddb::Reader;
use serde::Deserialize;
use tracing::{info, warn};

const GEO_IP_DIR_NAME: &str = "geo_ip";
const GEO_IP_FILE_NAME: &str = "user-country.mmdb";
const GEO_IP_DOWNLOAD_URL: &str =
    "https://github.com/sapics/ip-location-db/releases/download/latest/user-country.mmdb";
const GEO_IP_REFRESH_INTERVAL: Duration = Duration::from_hours(24 * 30);
const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

const GEO_IP_READER: OnceLock<RwLock<Option<Reader<Vec<u8>>>>> = OnceLock::new();
const GEI_IP_INIT_STARTED: AtomicBool = AtomicBool::new(false);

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

// Download geo-ip db at runtime...
async fn download_geo_ip_db() -> Option<Vec<u8>> {
    let client = match reqwest::Client::builder()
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
