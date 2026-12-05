use directories::{ProjectDirs, UserDirs};
use hydroxy_storage_io::android_saf;
use serde::{Deserialize, Deserializer, Serialize};
use std::fs::{self};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::OnceLock;
use tracing::info;

use crate::errors::ConfigError;

#[derive(Debug, Clone)]
struct AppPathsOverride {
    config_dir: PathBuf,
    data_dir: PathBuf,
}

static APP_PATHS_OVERRIDE: OnceLock<AppPathsOverride> = OnceLock::new();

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

fn path_exists_compat(path: &std::path::Path) -> bool {
    if android_saf::is_saf_path_ref(path) {
        android_saf::saf_exists(&path.to_string_lossy())
    } else {
        path.exists()
    }
}

fn create_dir_all_compat(path: &std::path::Path) -> std::io::Result<()> {
    if android_saf::is_saf_path_ref(path) {
        android_saf::saf_mkdirs(&path.to_string_lossy())
    } else {
        fs::create_dir_all(path)
    }
}

fn read_to_string_compat(path: &std::path::Path) -> std::io::Result<String> {
    if android_saf::is_saf_path_ref(path) {
        android_saf::saf_read_to_string(&path.to_string_lossy())
    } else {
        fs::read_to_string(path)
    }
}

fn write_bytes_compat(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    if android_saf::is_saf_path_ref(path) {
        android_saf::saf_write_bytes(&path.to_string_lossy(), data)
    } else {
        fs::write(path, data)
    }
}

impl HydroxyConfig {
    fn default() -> &'static str {
        let default_config_str = include_str!("../hydroxy_config.toml");
        default_config_str
    }

    pub fn init() -> Result<Self, ConfigError> {
        let config_dir = Self::config_dir()?;

        if !path_exists_compat(&config_dir) {
            create_dir_all_compat(&config_dir).map_err(|e| {
                ConfigError::Error(format!("Failed to create config directory: {}", e))
            })?;
        }

        let config_file_name = "hydroxy_config.toml";
        let config_file = config_dir.join(config_file_name);

        if !path_exists_compat(&config_file) {
            // First start: generate default username and a secure random password (qBittorrent style)
            let default_username = "admin".to_string();
            let plain_password = auth::generate_random_password(16);
            let hashed_password = auth::hash_password(&plain_password);

            let initial_toml = auth::update_credentials_in_toml_content(
                Self::default(),
                &default_username,
                &hashed_password,
            );

            write_bytes_compat(&config_file, initial_toml.as_bytes())
                .map_err(|e| ConfigError::Error(e.to_string()))?;
            if !android_saf::is_saf_path_ref(&config_file) {
                secure_file_permissions(&config_file);
            }

            let mut config: HydroxyConfig =
                toml::from_str(&initial_toml).map_err(|e| ConfigError::Error(e.to_string()))?;
            config.newly_generated_credentials = Some(GeneratedCredentials {
                username: default_username,
                password: plain_password,
            });

            return Ok(config);
        }

        let config_str =
            read_to_string_compat(&config_file).map_err(|e| ConfigError::Error(e.to_string()))?;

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
            let _ = write_bytes_compat(&config_file, updated_toml.as_bytes());
            if !android_saf::is_saf_path_ref(&config_file) {
                secure_file_permissions(&config_file);
            }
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

    pub fn set_app_dirs(config_dir: PathBuf, data_dir: PathBuf) {
        let _ = APP_PATHS_OVERRIDE.set(AppPathsOverride {
            config_dir,
            data_dir,
        });
    }

    /// Configures `HydroxyConfig` to use an isolated profile directory for the standalone
    /// client (falling back to `fallback_root_dir` on mobile platforms like Android/iOS).
    pub fn configure_standalone_profile(
        fallback_root_dir: Option<PathBuf>,
    ) -> Result<(), ConfigError> {
        if APP_PATHS_OVERRIDE.get().is_some() {
            return Ok(());
        }

        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            if let Some(root) = fallback_root_dir {
                Self::set_app_dirs(root.join("config"), root);
                return Ok(());
            }
        }

        if let Some(proj) = ProjectDirs::from("io.gitlab", "ForTheCommunity", "hydroxy_torrent") {
            Self::set_app_dirs(
                proj.config_dir().to_path_buf(),
                proj.data_dir().to_path_buf(),
            );
            return Ok(());
        }

        if let Some(root) = fallback_root_dir {
            Self::set_app_dirs(root.join("config"), root.join("data"));
            return Ok(());
        }

        Err(ConfigError::Error(
            "Unable to resolve application directories for Hydroxide.".into(),
        ))
    }

    /// Initializes configuration for the standalone client, generating
    /// cross-platform default paths and non-conflicting ports on first run.
    pub fn init_standalone(
        fallback_root_dir: Option<PathBuf>,
        default_download_dir: Option<PathBuf>,
    ) -> Result<Self, ConfigError> {
        Self::configure_standalone_profile(fallback_root_dir)?;

        let config_dir = Self::config_dir()?;
        if !path_exists_compat(&config_dir) {
            create_dir_all_compat(&config_dir).map_err(|e| {
                ConfigError::Error(format!("Failed to create config directory: {}", e))
            })?;
        }

        let config_file = config_dir.join("hydroxy_config.toml");
        if !path_exists_compat(&config_file) {
            let data_dir = Self::data_dir()?;
            let watch_dir = data_dir.join("dottorrents");
            let download_dir = default_download_dir
                .clone()
                .or_else(|| {
                    UserDirs::new().and_then(|u| u.download_dir().map(|d| d.join("Hydroxide")))
                })
                .unwrap_or_else(|| data_dir.join("downloads"));

            let _ = create_dir_all_compat(&watch_dir.join("General"));
            let _ = create_dir_all_compat(&download_dir);

            #[cfg(target_os = "android")]
            {
                // Keep internal metadata folders hidden from Android's media gallery scanner
                for hidden_dir in [
                    &config_dir,
                    &watch_dir,
                    &data_dir.join("state"),
                    &data_dir.join("logs"),
                ] {
                    let _ = create_dir_all_compat(hidden_dir);
                    let _ = write_bytes_compat(&hidden_dir.join(".nomedia"), b"");
                }
            }

            let default_username = "admin".to_string();
            let plain_password = auth::generate_random_password(16);
            let hashed_password = auth::hash_password(&plain_password);

            let initial_cfg = HydroxyConfig {
                network_config: NetworkConfig {
                    listen_address: "0.0.0.0".parse().unwrap(),
                    listen_port: 10999,
                    dht_enabled: true,
                    dht_port: 10999,
                    dht_bootstrap_routers: Vec::new(),
                    lpd_enabled: true,
                },
                limitations: Limitations::default(),
                storage_config: vec![StorageConfig {
                    name: "default".to_string(),
                    watch_directory: watch_dir.to_string_lossy().to_string(),
                    download_directory: download_dir.to_string_lossy().to_string(),
                    temp_directory: None,
                    reflection: false,
                    watch_directory_max_depth: 3,
                    max_active_downloads: None,
                }],
                remote_config: RemoteConfig {
                    rpc_enabled: false,
                    web_ui_enabled: false,
                    listen_address: "127.0.0.1".parse().unwrap(),
                    listen_port: 10001,
                    username: default_username,
                    password: hashed_password,
                },
                newly_generated_credentials: None,
            };

            let serialized = toml::to_string_pretty(&initial_cfg)
                .map_err(|e| ConfigError::Error(e.to_string()))?;
            write_bytes_compat(&config_file, serialized.as_bytes())
                .map_err(|e| ConfigError::Error(e.to_string()))?;
            if !android_saf::is_saf_path_ref(&config_file) {
                secure_file_permissions(&config_file);
            }
        }

        let mut cfg = Self::init()?;

        // If the caller explicitly passed a default_download_dir (e.g. Android switching
        // between Internal Storage and an SD Card SAF tree), keep the "default" storage
        // target in sync with the chosen download location.
        if let Some(desired_dl) = default_download_dir {
            let desired_str = desired_dl.to_string_lossy().to_string();
            if let Some(default_storage) =
                cfg.storage_config.iter_mut().find(|s| s.name == "default")
            {
                if default_storage.download_directory != desired_str {
                    default_storage.download_directory = desired_str;
                    if let Ok(serialized) = toml::to_string_pretty(&cfg) {
                        let _ = write_bytes_compat(&config_file, serialized.as_bytes());
                        if !android_saf::is_saf_path_ref(&config_file) {
                            secure_file_permissions(&config_file);
                        }
                    }
                }
            }
        }

        Ok(cfg)
    }

    pub fn data_dir() -> Result<PathBuf, ConfigError> {
        let data = if let Some(custom) = APP_PATHS_OVERRIDE.get() {
            custom.data_dir.clone()
        } else {
            Self::project_dirs()?.data_dir().to_path_buf()
        };
        if !path_exists_compat(&data) {
            let _ = create_dir_all_compat(&data);
        }
        Ok(data)
    }

    pub fn logs_dir() -> Result<PathBuf, ConfigError> {
        let data_dir = Self::data_dir()?;
        let logs = data_dir.join("logs");
        if !path_exists_compat(&logs) {
            let _ = create_dir_all_compat(&logs);
        }
        Ok(logs)
    }

    pub fn log_file_path() -> Result<PathBuf, ConfigError> {
        let logs = Self::logs_dir()?;
        Ok(logs.join("hydroxy.log"))
    }

    fn config_dir() -> Result<PathBuf, ConfigError> {
        if let Some(custom) = APP_PATHS_OVERRIDE.get() {
            Ok(custom.config_dir.clone())
        } else {
            let project_dir = Self::project_dirs()?;
            Ok(project_dir.config_dir().to_path_buf())
        }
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
        assert_eq!(config.limitations.slow_torrent_dl_rate_threshold_kbps, 10);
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
