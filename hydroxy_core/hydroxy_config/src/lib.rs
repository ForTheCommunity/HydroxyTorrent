use directories::ProjectDirs;
use serde::{Deserialize, Deserializer, Serialize};
use std::fs::{self};
use std::net::IpAddr;
use std::path::PathBuf;
use tracing::info;

use crate::errors::ConfigError;

pub mod auth;
pub mod errors;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedCredentials {
    pub username: String,
    pub password: String,
}

fn deserialize_storage_config<'de, D>(deserializer: D) -> Result<Vec<StorageConfig>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(StorageConfig),
        Many(Vec<StorageConfig>),
    }

    match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(item) => Ok(vec![item]),
        OneOrMany::Many(items) => Ok(items),
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HydroxyConfig {
    pub network_config: NetworkConfig,
    #[serde(default, alias = "Limitations")]
    pub limitations: Limitations,
    #[serde(deserialize_with = "deserialize_storage_config")]
    pub storage_config: Vec<StorageConfig>,
    pub remote_config: RemoteConfig,
    #[serde(skip)]
    pub newly_generated_credentials: Option<GeneratedCredentials>,
}

fn default_true() -> bool {
    true
}

fn default_dht_port() -> u16 {
    9999
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NetworkConfig {
    pub listen_address: IpAddr,
    pub listen_port: u16,
    #[serde(default = "default_true")]
    pub dht_enabled: bool,
    #[serde(default = "default_dht_port")]
    pub dht_port: u16,
    #[serde(default)]
    pub dht_bootstrap_routers: Vec<String>,
    #[serde(default = "default_true")]
    pub lpd_enabled: bool,
}

fn default_max_active_downloads() -> usize {
    15
}

fn default_max_active_uploads() -> usize {
    5
}

fn default_watch_directory_max_depth() -> usize {
    3
}

fn default_zero_u64() -> u64 {
    0
}

fn default_max_peers_per_torrent() -> usize {
    50
}

fn default_max_total_peers() -> usize {
    300
}

fn default_dont_count_slow_torrents() -> bool {
    true
}

fn default_slow_torrent_dl_rate_threshold_kbps() -> u64 {
    10
}

fn default_slow_torrent_inactive_timer_secs() -> u64 {
    60
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Limitations {
    #[serde(default = "default_max_active_downloads")]
    pub max_active_downloads: usize,
    #[serde(default = "default_max_active_uploads")]
    pub max_active_uploads: usize,
    #[serde(default = "default_dont_count_slow_torrents")]
    pub dont_count_slow_torrents: bool,
    #[serde(default = "default_slow_torrent_dl_rate_threshold_kbps")]
    pub slow_torrent_dl_rate_threshold_kbps: u64,
    #[serde(default = "default_slow_torrent_inactive_timer_secs")]
    pub slow_torrent_inactive_timer_secs: u64,
    #[serde(default = "default_zero_u64")]
    pub max_download_speed_kbps: u64,
    #[serde(default = "default_zero_u64")]
    pub max_upload_speed_kbps: u64,
    #[serde(default = "default_max_peers_per_torrent")]
    pub max_peers_per_torrent: usize,
    #[serde(default = "default_max_total_peers")]
    pub max_total_peers: usize,
}

impl Limitations {
    pub fn slow_dl_rate_threshold_bytes(&self) -> f64 {
        (self.slow_torrent_dl_rate_threshold_kbps * 1024) as f64
    }
}

impl Default for Limitations {
    fn default() -> Self {
        Self {
            max_active_downloads: default_max_active_downloads(),
            max_active_uploads: default_max_active_uploads(),
            dont_count_slow_torrents: default_dont_count_slow_torrents(),
            slow_torrent_dl_rate_threshold_kbps: default_slow_torrent_dl_rate_threshold_kbps(),
            slow_torrent_inactive_timer_secs: default_slow_torrent_inactive_timer_secs(),
            max_download_speed_kbps: default_zero_u64(),
            max_upload_speed_kbps: default_zero_u64(),
            max_peers_per_torrent: default_max_peers_per_torrent(),
            max_total_peers: default_max_total_peers(),
        }
    }
}

fn default_storage_name() -> String {
    "default".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StorageConfig {
    #[serde(default = "default_storage_name")]
    pub name: String,
    pub watch_directory: String,
    pub download_directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_directory: Option<String>,
    #[serde(default)]
    pub reflection: bool,
    #[serde(default = "default_watch_directory_max_depth")]
    pub watch_directory_max_depth: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_active_downloads: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RemoteConfig {
    pub rpc_enabled: bool,
    pub web_ui_enabled: bool,
    pub listen_address: IpAddr,
    pub listen_port: u16,
    pub username: String,
    pub password: String,
}

impl RemoteConfig {
    pub fn verify_credentials(&self, username: &str, password: &str) -> bool {
        if self.username != username {
            return false;
        }
        crate::auth::verify_password(password, &self.password)
    }
}

#[cfg(unix)]
pub fn secure_file_permissions(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
pub fn secure_file_permissions(_path: &std::path::Path) {}

impl HydroxyConfig {
    fn default() -> &'static str {
        let default_config_str = include_str!("../hydroxy_config.toml");
        default_config_str
    }

    pub fn init() -> Result<Self, ConfigError> {
        let config_dir = Self::config_dir()?;

        if !config_dir.exists() {
            fs::create_dir_all(&config_dir).map_err(|e| {
                ConfigError::Error(format!("Failed to create config directory: {}", e))
            })?;
        }

        let config_file_name = "hydroxy_config.toml";
        let config_file = config_dir.join(config_file_name);

        if !config_file.exists() {
            // First start: generate default username and a secure random password (qBittorrent style)
            let default_username = "admin".to_string();
            let plain_password = auth::generate_random_password(16);
            let hashed_password = auth::hash_password(&plain_password);

            let initial_toml = auth::update_credentials_in_toml_content(
                Self::default(),
                &default_username,
                &hashed_password,
            );

            fs::write(&config_file, &initial_toml)
                .map_err(|e| ConfigError::Error(e.to_string()))?;
            secure_file_permissions(&config_file);

            let mut config: HydroxyConfig =
                toml::from_str(&initial_toml).map_err(|e| ConfigError::Error(e.to_string()))?;
            config.newly_generated_credentials = Some(GeneratedCredentials {
                username: default_username,
                password: plain_password,
            });

            return Ok(config);
        }

        let config_str =
            fs::read_to_string(&config_file).map_err(|e| ConfigError::Error(e.to_string()))?;

        let mut config: HydroxyConfig =
            toml::from_str(&config_str).map_err(|e| ConfigError::Error(e.to_string()))?;

        let mut needs_file_update = false;
        let mut newly_generated = None;

        // Ensure username is not empty
        if config.remote_config.username.trim().is_empty() {
            config.remote_config.username = "admin".to_string();
            needs_file_update = true;
        }

        let current_pwd = config.remote_config.password.trim();
        if current_pwd.is_empty() {
            // No password was set: generate a random password (qBittorrent style)
            let plain_password = auth::generate_random_password(16);
            let hashed_password = auth::hash_password(&plain_password);

            config.remote_config.password = hashed_password;
            newly_generated = Some(GeneratedCredentials {
                username: config.remote_config.username.clone(),
                password: plain_password,
            });
            needs_file_update = true;
        } else if !auth::is_hashed(current_pwd) {
            // Plain text password provided in config: auto-hash it (Transmission style)
            let hashed_password = auth::hash_password(current_pwd);
            info!("Auto-hashing plain-text password from config file...");
            config.remote_config.password = hashed_password;
            needs_file_update = true;
        }

        if needs_file_update {
            let updated_toml = auth::update_credentials_in_toml_content(
                &config_str,
                &config.remote_config.username,
                &config.remote_config.password,
            );
            let _ = fs::write(&config_file, updated_toml);
            secure_file_permissions(&config_file);
        }

        config.newly_generated_credentials = newly_generated;
        Ok(config)
    }

    /// Returns the effective max active downloads limit, respecting legacy `storage_config.max_active_downloads`
    /// if set while prioritizing `limitations.max_active_downloads`.
    pub fn effective_max_active_downloads(&self) -> usize {
        for storage in &self.storage_config {
            if let Some(storage_limit) = storage.max_active_downloads {
                if self.limitations.max_active_downloads == default_max_active_downloads()
                    && storage_limit != default_max_active_downloads()
                {
                    return storage_limit;
                }
            }
        }
        self.limitations.max_active_downloads
    }

    pub fn get_storage(&self, name: &str) -> Option<&StorageConfig> {
        self.storage_config.iter().find(|s| s.name == name)
    }

    pub fn default_storage(&self) -> Option<&StorageConfig> {
        self.storage_config.first()
    }

    pub fn config_file_path() -> Result<PathBuf, ConfigError> {
        let config_dir = Self::config_dir()?;
        Ok(config_dir.join("hydroxy_config.toml"))
    }

    pub fn state_dir() -> Result<PathBuf, ConfigError> {
        let data_dir = Self::data_dir()?;
        Ok(data_dir.join("state").to_path_buf())
    }

    pub fn data_dir() -> Result<PathBuf, ConfigError> {
        let project_dir = Self::project_dirs()?;
        let data = project_dir.data_dir().to_path_buf();
        if !data.exists() {
            let _ = fs::create_dir_all(&data);
        }
        Ok(data)
    }

    pub fn logs_dir() -> Result<PathBuf, ConfigError> {
        let data_dir = Self::data_dir()?;
        let logs = data_dir.join("logs");
        if !logs.exists() {
            let _ = fs::create_dir_all(&logs);
        }
        Ok(logs)
    }

    pub fn log_file_path() -> Result<PathBuf, ConfigError> {
        let logs = Self::logs_dir()?;
        Ok(logs.join("hydroxy.log"))
    }

    fn config_dir() -> Result<PathBuf, ConfigError> {
        let project_dir = Self::project_dirs()?;
        Ok(project_dir.config_dir().to_path_buf())
    }

    pub fn project_dirs() -> Result<ProjectDirs, ConfigError> {
        ProjectDirs::from("org", "forthecommunity", "hydroxy_torrent").ok_or_else(|| {
            ConfigError::Error(
                "No valid home directory path could be retrieved from the operating system.".into(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_file_path() {
        let path = HydroxyConfig::config_file_path().expect("Failed to get config path");
        assert!(path.ends_with(".config/hydroxy_torrent/hydroxy_config.toml"));
    }

    #[test]
    fn test_deserialize_legacy_config_without_limitations() {
        let toml_str = r#"
[network_config]
listen_address = "0.0.0.0"
listen_port = 9999

[storage_config]
watch_directory = "/tmp/watch"
download_directory = "/tmp/downloads"
max_active_downloads = 7
watch_directory_max_depth = 2

[remote_config]
rpc_enabled = true
web_ui_enabled = false
listen_address = "127.0.0.1"
listen_port = 10000
username = "admin"
password = "hashed_password"
"#;
        let config: HydroxyConfig =
            toml::from_str(toml_str).expect("Failed to deserialize legacy config");
        assert_eq!(config.effective_max_active_downloads(), 7);
        assert!(config.network_config.lpd_enabled);
        assert_eq!(config.limitations.max_active_uploads, 5);
        assert_eq!(config.limitations.dont_count_slow_torrents, true);
        assert_eq!(
            config.limitations.slow_torrent_dl_rate_threshold_kbps,
            10
        );
        assert_eq!(config.limitations.slow_torrent_inactive_timer_secs, 60);
        assert_eq!(config.limitations.max_peers_per_torrent, 50);
        assert_eq!(config.limitations.max_total_peers, 300);
        assert_eq!(config.storage_config[0].watch_directory_max_depth, 2);
        assert_eq!(config.storage_config[0].name, "default");
    }

    #[test]
    fn test_deserialize_multiple_storage_configs() {
        let toml_str = r#"
[network_config]
listen_address = "0.0.0.0"
listen_port = 9999

[[storage_config]]
name = "ssd"
watch_directory = "/mnt/nvme/watch"
download_directory = "/mnt/nvme/downloads"
temp_directory = "/mnt/nvme/incomplete"

[[storage_config]]
name = "hdd"
watch_directory = "/mnt/hdd/watch"
download_directory = "/mnt/hdd/downloads"

[remote_config]
rpc_enabled = true
web_ui_enabled = false
listen_address = "127.0.0.1"
listen_port = 10000
username = "admin"
password = "hashed_password"
"#;
        let config: HydroxyConfig =
            toml::from_str(toml_str).expect("Failed to deserialize multiple storages");
        assert_eq!(config.storage_config.len(), 2);
        assert_eq!(config.storage_config[0].name, "ssd");
        assert_eq!(
            config.storage_config[0].temp_directory.as_deref(),
            Some("/mnt/nvme/incomplete")
        );
        assert_eq!(config.storage_config[1].name, "hdd");
        assert_eq!(config.storage_config[1].temp_directory, None);
        assert_eq!(
            config.get_storage("hdd").unwrap().download_directory,
            "/mnt/hdd/downloads"
        );
    }

    #[test]
    fn test_deserialize_new_config_with_limitations() {
        let toml_str = r#"
[network_config]
listen_address = "0.0.0.0"
listen_port = 9999

[limitations]
max_active_downloads = 25
max_active_uploads = 10
max_download_speed_kbps = 5000
max_upload_speed_kbps = 1000
max_peers_per_torrent = 60
max_total_peers = 400

[storage_config]
watch_directory = "/tmp/watch"
download_directory = "/tmp/downloads"
watch_directory_max_depth = 3

[remote_config]
rpc_enabled = true
web_ui_enabled = false
listen_address = "127.0.0.1"
listen_port = 10000
username = "admin"
password = "hashed_password"
"#;
        let config: HydroxyConfig =
            toml::from_str(toml_str).expect("Failed to deserialize new config");
        assert_eq!(config.limitations.max_active_downloads, 25);
        assert_eq!(config.limitations.max_active_uploads, 10);
        assert_eq!(config.limitations.max_download_speed_kbps, 5000);
        assert_eq!(config.limitations.max_upload_speed_kbps, 1000);
        assert_eq!(config.limitations.max_peers_per_torrent, 60);
        assert_eq!(config.limitations.max_total_peers, 400);
        assert_eq!(config.effective_max_active_downloads(), 25);
    }

    #[test]
    fn test_deserialize_limitations_section() {
        let toml_str = r#"
[network_config]
listen_address = "0.0.0.0"
listen_port = 9999

[Limitations]
max_active_downloads = 15

[storage_config]
watch_directory = "/tmp/watch"
download_directory = "/tmp/downloads"

[remote_config]
rpc_enabled = true
web_ui_enabled = false
listen_address = "127.0.0.1"
listen_port = 10000
username = "admin"
password = "hashed_password"
"#;
        let config: HydroxyConfig =
            toml::from_str(toml_str).expect("Failed to deserialize limitations config");
        assert_eq!(config.limitations.max_active_downloads, 15);
        assert_eq!(config.effective_max_active_downloads(), 15);
        assert_eq!(config.limitations.max_active_uploads, 5);
    }

    #[test]
    fn test_embedded_default_config_parses_cleanly() {
        let updated = auth::update_credentials_in_toml_content(
            HydroxyConfig::default(),
            "admin",
            "$pbkdf2-sha256$i=100000$c2FsdA==$a2V5",
        );
        let cfg: HydroxyConfig =
            toml::from_str(&updated).expect("Embedded hydroxy_config.toml must always parse");
        assert!(cfg.network_config.listen_address.is_unspecified());
        assert_eq!(cfg.network_config.listen_port, 9999);
        assert!(cfg.network_config.dht_enabled);
        assert_eq!(cfg.network_config.dht_port, 9999);
        assert!(cfg.network_config.dht_bootstrap_routers.is_empty());
        assert_eq!(cfg.remote_config.username, "admin");
        assert_eq!(cfg.limitations.max_active_downloads, 15);
    }
}
