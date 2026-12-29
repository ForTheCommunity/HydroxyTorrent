use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use base64::Engine;
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};

use crate::backend::{BackendCapabilities, BackendMeta, BoxFuture, HydroxyBackend};
use crate::models::{
    BackendConnectionState, SavedAccount, SavedAccountsStore, ServerPingResult, ServerPingStatus,
    StorageTarget, SystemStats, TorrentDetail, TorrentItem, TorrentLimits,
};

#[derive(Debug, Clone)]
struct HttpAuthState {
    base_url: String,
    token: Option<String>,
    username: Option<String>,
    session_authenticated: bool,
    connection_state: BackendConnectionState,
    has_ever_connected: bool,
    consecutive_failures: u32,
}

#[derive(Clone)]
pub struct HttpDaemonClient {
    client: Client,
    state: Arc<RwLock<HttpAuthState>>,
}

impl HttpDaemonClient {
    pub fn plain_reqwest_client() -> Client {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| Client::new())
        }
        #[cfg(target_arch = "wasm32")]
        {
            Client::new()
        }
    }

    pub fn detect_initial_base_url() -> String {
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(window) = web_sys::window()
                && let Ok(origin) = window.location().origin()
                && !origin.is_empty()
                && origin != "null"
            {
                return origin;
            }
        }
        "http://127.0.0.1:10000".to_string()
    }

    pub fn new(base_url: Option<String>) -> Self {
        let initial = base_url
            .filter(|s| !s.trim().is_empty())
            .map(|s| SavedAccount::normalize_host(&s))
            .unwrap_or_else(Self::detect_initial_base_url);

        Self {
            client: Self::plain_reqwest_client(),
            state: Arc::new(RwLock::new(HttpAuthState {
                base_url: initial,
                token: None,
                username: None,
                session_authenticated: false,
                connection_state: BackendConnectionState::Connecting,
                has_ever_connected: false,
                consecutive_failures: 0,
            })),
        }
    }

    pub fn base_url(&self) -> String {
        self.state.read().unwrap().base_url.clone()
    }

    pub fn token(&self) -> Option<String> {
        self.state.read().unwrap().token.clone()
    }

    pub fn username(&self) -> Option<String> {
        self.state.read().unwrap().username.clone()
    }

    pub fn is_authenticated(&self) -> bool {
        let g = self.state.read().unwrap();
        g.session_authenticated || g.token.as_deref().is_some_and(|t| !t.is_empty())
    }

    pub fn connection_state(&self) -> BackendConnectionState {
        self.state.read().unwrap().connection_state
    }

    pub fn set_base_url(&self, url: &str) {
        self.state.write().unwrap().base_url = SavedAccount::normalize_host(url);
    }

    pub fn restore_session(&self, host: &str, token: &str, username: &str) {
        let mut g = self.state.write().unwrap();
        g.base_url = SavedAccount::normalize_host(host);
        g.token = if token.is_empty() {
            None
        } else {
            Some(token.to_string())
        };
        g.session_authenticated = !token.is_empty();
        g.username = if username.is_empty() {
            None
        } else {
            Some(username.to_string())
        };
    }

    pub fn mark_connected(&self) {
        let mut g = self.state.write().unwrap();
        g.has_ever_connected = true;
        g.consecutive_failures = 0;
        g.connection_state = BackendConnectionState::Connected;
    }

    pub fn mark_disconnected(&self) {
        let mut g = self.state.write().unwrap();
        g.consecutive_failures = g.consecutive_failures.saturating_add(1);
        if g.has_ever_connected && g.consecutive_failures < 2 {
            return;
        }
        g.connection_state = if g.has_ever_connected {
            BackendConnectionState::Disconnected
        } else {
            BackendConnectionState::Connecting
        };
    }

    pub fn reset_connection_state(&self) {
        let mut g = self.state.write().unwrap();
        g.has_ever_connected = false;
        g.consecutive_failures = 0;
        g.connection_state = BackendConnectionState::Connecting;
    }

    fn apply_auth(&self, req: RequestBuilder) -> RequestBuilder {
        let token = self.token();
        let req = if let Some(ref tok) = token
            && !tok.is_empty()
        {
            req.header("Authorization", format!("Bearer {tok}"))
                .header("X-Hydroxy-Token", tok)
        } else {
            req
        };
        #[cfg(target_arch = "wasm32")]
        let req = req.fetch_credentials_include();
        req
    }

    pub async fn login(
        &self,
        server_host_url: Option<&str>,
        username: &str,
        password: &str,
    ) -> Result<bool, String> {
        if let Some(url) = server_host_url
            && !url.trim().is_empty()
        {
            self.set_base_url(url);
        }
        let url = format!("{}/api/auth/login", self.base_url());
        let resp = self
            .apply_auth(self.client.post(&url))
            .json(&json!({ "username": username, "password": password }))
            .send()
            .await
            .map_err(|e| format_connection_error(&e.to_string(), &self.base_url()))?;

        if resp.status().as_u16() == 401 {
            return Ok(false);
        }
        if !resp.status().is_success() {
            return Err(format!("Login failed (HTTP {})", resp.status().as_u16()));
        }

        let data: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid login JSON: {e}"))?;
        let token = data
            .get("token")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let user = data
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or(username)
            .to_string();

        {
            let mut g = self.state.write().unwrap();
            g.token = token;
            g.session_authenticated = true;
            g.username = Some(user);
            g.has_ever_connected = true;
            g.consecutive_failures = 0;
            g.connection_state = BackendConnectionState::Connected;
        }
        Ok(true)
    }

    pub async fn switch_account(&self) {
        {
            let mut g = self.state.write().unwrap();
            g.token = None;
            g.session_authenticated = false;
            g.username = None;
        }
        self.reset_connection_state();
        SessionStorage::set_active_account(None);
    }

    pub async fn logout(&self) {
        if self.is_authenticated() {
            let url = format!("{}/api/auth/logout", self.base_url());
            let _ = self.apply_auth(self.client.post(&url)).send().await;
        }
        {
            let mut g = self.state.write().unwrap();
            g.token = None;
            g.session_authenticated = false;
            g.username = None;
        }
        self.reset_connection_state();
        SessionStorage::clear_active_session();
    }

    pub async fn test_connection(&self) -> ServerPingResult {
        let base = self.base_url();
        let url = format!("{base}/api/test");
        let resp = match self.apply_auth(self.client.get(&url)).send().await {
            Ok(r) => r,
            Err(e) => {
                self.mark_disconnected();
                return ServerPingResult {
                    status: ServerPingStatus::Unreachable,
                    username: None,
                    error: Some(format_connection_error(&e.to_string(), &base)),
                };
            }
        };
        if !resp.status().is_success() {
            return ServerPingResult {
                status: ServerPingStatus::Unreachable,
                username: None,
                error: Some(format!("HTTP {}", resp.status().as_u16())),
            };
        }
        match resp.json::<Value>().await {
            Ok(data) => {
                self.mark_connected();
                let auth = data
                    .get("authenticated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let user = data
                    .get("username")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                if auth {
                    let mut g = self.state.write().unwrap();
                    g.session_authenticated = true;
                    if let Some(ref u) = user
                        && !u.is_empty()
                    {
                        g.username = Some(u.clone());
                    }
                    ServerPingResult {
                        status: ServerPingStatus::Authenticated,
                        username: g.username.clone(),
                        error: None,
                    }
                } else {
                    self.state.write().unwrap().session_authenticated = false;
                    ServerPingResult {
                        status: ServerPingStatus::Unauthenticated,
                        username: None,
                        error: None,
                    }
                }
            }
            Err(e) => ServerPingResult {
                status: ServerPingStatus::Unreachable,
                username: None,
                error: Some(e.to_string()),
            },
        }
    }

    pub async fn ping_endpoint(host: &str, token: Option<&str>) -> ServerPingResult {
        let base = SavedAccount::normalize_host(host);
        let client = Self::plain_reqwest_client();
        let mut req = client.get(format!("{base}/api/test"));
        if let Some(tok) = token
            && !tok.is_empty()
        {
            req = req
                .header("Authorization", format!("Bearer {tok}"))
                .header("X-Hydroxy-Token", tok);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
                Ok(data) => {
                    if data
                        .get("authenticated")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        ServerPingResult {
                            status: ServerPingStatus::Authenticated,
                            username: data
                                .get("username")
                                .and_then(Value::as_str)
                                .map(ToString::to_string),
                            error: None,
                        }
                    } else {
                        ServerPingResult {
                            status: ServerPingStatus::Unauthenticated,
                            username: None,
                            error: None,
                        }
                    }
                }
                Err(e) => ServerPingResult {
                    status: ServerPingStatus::Unreachable,
                    username: None,
                    error: Some(e.to_string()),
                },
            },
            Ok(resp) => ServerPingResult {
                status: ServerPingStatus::Unreachable,
                username: None,
                error: Some(format!("HTTP {}", resp.status().as_u16())),
            },
            Err(e) => ServerPingResult {
                status: ServerPingStatus::Unreachable,
                username: None,
                error: Some(format_connection_error(&e.to_string(), &base)),
            },
        }
    }
}

pub struct HttpDaemonBackend {
    pub client: HttpDaemonClient,
    pub is_web: bool,
}

impl HttpDaemonBackend {
    pub fn new(base_url: Option<String>) -> Self {
        Self {
            client: HttpDaemonClient::new(base_url),
            is_web: cfg!(target_arch = "wasm32"),
        }
    }

    pub fn from_client(client: HttpDaemonClient) -> Self {
        Self {
            client,
            is_web: cfg!(target_arch = "wasm32"),
        }
    }
}

impl HydroxyBackend for HttpDaemonBackend {
    fn meta(&self) -> BackendMeta {
        BackendMeta {
            app_title: "Hydroxy RC".to_string(),
            app_subtitle: "Remote Client".to_string(),
            app_version: crate::updates::current_app_version().to_string(),
            process_memory_label: "Daemon".to_string(),
            shutdown_label: "Shutdown".to_string(),
            shutdown_dialog_title: "Shutdown Daemon".to_string(),
            shutdown_dialog_message: "Are you sure you want to shut down the HydroxyTorrent daemon?\n\nAll active torrent downloads, seeding, and connections will be terminated.".to_string(),
            use_remote_logo: true,
            flatpak_id: Some("io.gitlab.ForTheCommunity.hydroxy_rc".to_string()),
        }
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            supports_logout: true,
            supports_switch_account: !self.is_web,
            supports_add_torrent: true,
            supports_magnet: true,
            supports_category_management: true,
        }
    }

    fn is_ready(&self) -> bool {
        self.client.is_authenticated()
    }

    fn connection_state(&self) -> BackendConnectionState {
        self.client.connection_state()
    }

    fn get_torrents(&self) -> BoxFuture<'_, Result<Vec<TorrentItem>, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let base = client.base_url();
            let resp = client
                .apply_auth(client.client.get(format!("{base}/api/torrents")))
                .send()
                .await
                .map_err(|e| {
                    client.mark_disconnected();
                    format_connection_error(&e.to_string(), &base)
                })?;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status().as_u16()));
            }
            let items = resp
                .json::<Vec<TorrentItem>>()
                .await
                .map_err(|e| format!("Invalid torrents JSON: {e}"))?;
            client.mark_connected();
            Ok(items)
        })
    }

    fn get_storages(&self) -> BoxFuture<'_, Result<Vec<StorageTarget>, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let base = client.base_url();
            let resp = client
                .apply_auth(client.client.get(format!("{base}/api/storages")))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Ok(Vec::new());
            }
            Ok(resp.json::<Vec<StorageTarget>>().await.unwrap_or_default())
        })
    }

    fn get_torrent_detail(
        &self,
        info_hash: String,
    ) -> BoxFuture<'_, Result<TorrentDetail, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let base = client.base_url();
            let resp = client
                .apply_auth(client.client.get(format!("{base}/api/torrent/{info_hash}")))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status().as_u16()));
            }
            resp.json::<TorrentDetail>()
                .await
                .map_err(|e| format!("Invalid detail JSON: {e}"))
        })
    }

    fn get_system_stats(&self) -> BoxFuture<'_, Result<SystemStats, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let base = client.base_url();
            let resp = client
                .apply_auth(
                    client
                        .client
                        .get(format!("{base}/api/system/stats"))
                        .header("Cache-Control", "no-cache"),
                )
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status().as_u16()));
            }
            resp.json::<SystemStats>()
                .await
                .map_err(|e| format!("Invalid stats JSON: {e}"))
        })
    }

    fn get_major_logs(&self) -> BoxFuture<'_, Result<String, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let base = client.base_url();
            let resp = client
                .apply_auth(client.client.get(format!("{base}/api/logs")))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let text = resp.text().await.map_err(|e| e.to_string())?;
            if let Ok(val) = serde_json::from_str::<Value>(&text)
                && let Some(logs) = val.get("logs").and_then(Value::as_str)
            {
                return Ok(logs.to_string());
            }
            Ok(text)
        })
    }

    fn get_minor_logs(&self, sub_id: String) -> BoxFuture<'_, Result<Vec<String>, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let base = client.base_url();
            let resp = client
                .apply_auth(
                    client
                        .client
                        .get(format!("{base}/api/logs/minor?sub_id={sub_id}")),
                )
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let val: Value = resp.json().await.map_err(|e| e.to_string())?;
            let list = val
                .get("logs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            Ok(list)
        })
    }

    fn unsubscribe_minor_logs(&self, sub_id: String) -> BoxFuture<'_, ()> {
        let client = self.client.clone();
        Box::pin(async move {
            let base = client.base_url();
            let _ = client
                .apply_auth(
                    client
                        .client
                        .delete(format!("{base}/api/logs/minor?sub_id={sub_id}")),
                )
                .send()
                .await;
        })
    }

    fn pause_torrent(&self, info_hash: String) -> BoxFuture<'_, bool> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrent/{info_hash}/pause", client.base_url());
            client
                .apply_auth(client.client.post(&url))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        })
    }

    fn resume_torrent(&self, info_hash: String) -> BoxFuture<'_, bool> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrent/{info_hash}/resume", client.base_url());
            client
                .apply_auth(client.client.post(&url))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        })
    }

    fn recheck_torrent(&self, info_hash: String) -> BoxFuture<'_, bool> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrent/{info_hash}/recheck", client.base_url());
            client
                .apply_auth(client.client.post(&url))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        })
    }

    fn reannounce_torrent(&self, info_hash: String) -> BoxFuture<'_, bool> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrent/{info_hash}/reannounce", client.base_url());
            client
                .apply_auth(client.client.post(&url))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        })
    }

    fn set_sequential(&self, info_hash: String, sequential: bool) -> BoxFuture<'_, bool> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrent/{info_hash}/sequential", client.base_url());
            client
                .apply_auth(client.client.post(&url))
                .json(&json!({ "sequential": sequential }))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        })
    }

    fn set_torrent_limits(&self, info_hash: String, limits: TorrentLimits) -> BoxFuture<'_, bool> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrent/{info_hash}/limits", client.base_url());
            client
                .apply_auth(client.client.post(&url))
                .json(&json!({
                    "max_download_speed_kbps": limits.max_download_speed_kbps,
                    "max_upload_speed_kbps": limits.max_upload_speed_kbps,
                    "max_peers": limits.max_peers,
                }))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        })
    }

    fn set_file_priorities(
        &self,
        info_hash: String,
        priorities: HashMap<usize, u8>,
    ) -> BoxFuture<'_, bool> {
        let client = self.client.clone();
        Box::pin(async move {
            if priorities.is_empty() {
                return true;
            }
            let url = format!(
                "{}/api/torrent/{info_hash}/files/priority",
                client.base_url()
            );
            let list: Vec<Value> = priorities
                .into_iter()
                .map(|(id, p)| json!({ "id": id, "priority": p }))
                .collect();
            client
                .apply_auth(client.client.post(&url))
                .json(&json!({ "priorities": list }))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        })
    }

    fn remove_torrent(&self, info_hash: String, delete_files: bool) -> BoxFuture<'_, bool> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrent/{info_hash}/remove", client.base_url());
            client
                .apply_auth(client.client.post(&url))
                .json(&json!({ "delete_files": delete_files }))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success())
        })
    }

    fn add_torrent_bytes(
        &self,
        file_name: String,
        bytes: Vec<u8>,
        storage: String,
        category: String,
        sequential: bool,
        file_priorities: Option<Vec<u8>>,
    ) -> BoxFuture<'_, Result<String, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrents/upload", client.base_url());
            let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
            let mut body = json!({
                "filename": file_name,
                "torrent_base64": encoded,
                "storage": storage,
                "category": category,
                "sequential": sequential,
            });
            if let Some(prios) = file_priorities {
                body["file_priorities"] = json!(prios);
            }
            let resp = client
                .apply_auth(client.client.post(&url))
                .json(&body)
                .send()
                .await
                .map_err(|e| format_connection_error(&e.to_string(), &client.base_url()))?;
            let status = resp.status();
            let val: Value = resp.json().await.unwrap_or_default();
            if status.is_success() {
                Ok(val
                    .get("info_hash")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string())
            } else {
                Err(val
                    .get("error")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| {
                        format!("Failed to upload .torrent (HTTP {})", status.as_u16())
                    }))
            }
        })
    }

    fn fetch_magnet_metadata(
        &self,
        magnet_uri: String,
        timeout_secs: u32,
    ) -> BoxFuture<'_, Result<Vec<u8>, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrents/magnet/metadata", client.base_url());
            let resp = client
                .apply_auth(client.client.post(&url))
                .json(&json!({
                    "magnet_uri": magnet_uri,
                    "timeout_secs": timeout_secs,
                }))
                .send()
                .await
                .map_err(|e| format_connection_error(&e.to_string(), &client.base_url()))?;
            let status = resp.status();
            let val: Value = resp.json().await.unwrap_or_default();
            if !status.is_success() {
                return Err(val
                    .get("error")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| {
                        format!("Failed to fetch magnet metadata (HTTP {})", status.as_u16())
                    }));
            }
            let b64 = val
                .get("torrent_base64")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if b64.is_empty() {
                return Err("Daemon returned empty metadata.".to_string());
            }
            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|e| format!("Invalid metadata base64: {e}"))
        })
    }

    fn add_magnet(
        &self,
        magnet_uri: String,
        storage: String,
        category: String,
        sequential: bool,
    ) -> BoxFuture<'_, Result<String, String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/torrents/magnet", client.base_url());
            let resp = client
                .apply_auth(client.client.post(&url))
                .json(&json!({
                    "magnet": magnet_uri,
                    "storage": storage,
                    "category": category,
                    "sequential": sequential,
                }))
                .send()
                .await
                .map_err(|e| format_connection_error(&e.to_string(), &client.base_url()))?;
            let status = resp.status();
            let val: Value = resp.json().await.unwrap_or_default();
            if status.is_success() {
                Ok(val
                    .get("info_hash")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string())
            } else {
                Err(val
                    .get("error")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("Failed to add magnet (HTTP {})", status.as_u16())))
            }
        })
    }

    fn create_category(
        &self,
        storage: String,
        category: String,
    ) -> BoxFuture<'_, Result<(), String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/categories", client.base_url());
            let resp = client
                .apply_auth(client.client.post(&url))
                .json(&json!({ "storage": storage, "category": category }))
                .send()
                .await
                .map_err(|e| format_connection_error(&e.to_string(), &client.base_url()))?;
            let status = resp.status();
            if status.is_success() {
                Ok(())
            } else {
                let val: Value = resp.json().await.unwrap_or_default();
                Err(val
                    .get("error")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| {
                        format!("Failed to create category (HTTP {})", status.as_u16())
                    }))
            }
        })
    }

    fn delete_category(
        &self,
        storage: String,
        category: String,
        remove_torrents: bool,
        delete_files: bool,
    ) -> BoxFuture<'_, Result<(), String>> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/categories/delete", client.base_url());
            let resp = client
                .apply_auth(client.client.post(&url))
                .json(&json!({
                    "storage": storage,
                    "category": category,
                    "remove_torrents": remove_torrents,
                    "delete_files": delete_files,
                }))
                .send()
                .await
                .map_err(|e| format_connection_error(&e.to_string(), &client.base_url()))?;
            let status = resp.status();
            if status.is_success() {
                Ok(())
            } else {
                let val: Value = resp.json().await.unwrap_or_default();
                Err(val
                    .get("error")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| {
                        format!("Failed to delete category (HTTP {})", status.as_u16())
                    }))
            }
        })
    }

    fn switch_account(&self) -> BoxFuture<'_, ()> {
        let client = self.client.clone();
        Box::pin(async move {
            client.switch_account().await;
        })
    }

    fn logout(&self) -> BoxFuture<'_, ()> {
        let client = self.client.clone();
        Box::pin(async move {
            client.logout().await;
        })
    }

    fn shutdown(&self) -> BoxFuture<'_, bool> {
        let client = self.client.clone();
        Box::pin(async move {
            let url = format!("{}/api/shutdown", client.base_url());
            match client.apply_auth(client.client.post(&url)).send().await {
                Ok(r) => r.status().is_success(),
                Err(_) => true, // Connection closed as daemon terminates
            }
        })
    }
}

pub fn format_connection_error(msg: &str, host: &str) -> String {
    if msg.contains("Connection refused")
        || msg.contains("error sending request")
        || msg.contains("connect")
    {
        format!(
            "Could not connect to HydroxyTorrent daemon at {host}. Verify that hydroxy_daemon is running and reachable."
        )
    } else if msg.contains("timed out") || msg.contains("timeout") {
        format!("Connection timed out waiting for daemon at {host}.")
    } else {
        format!("Connection failed ({host}): {msg}")
    }
}

/// Cross-platform persistence for saved RC accounts & UI preferences (theme).
pub struct SessionStorage;

impl SessionStorage {
    #[cfg(target_arch = "wasm32")]
    const ACCOUNTS_KEY: &str = "hydroxy_rc_accounts_v1";
    #[cfg(target_arch = "wasm32")]
    const THEME_KEY: &str = "hydroxy_theme_v1";

    #[cfg(not(target_arch = "wasm32"))]
    fn config_dir() -> Option<std::path::PathBuf> {
        directories::ProjectDirs::from("io.gitlab", "ForTheCommunity", "HydroxyTorrent")
            .map(|d| d.config_dir().to_path_buf())
    }

    pub fn load_accounts() -> SavedAccountsStore {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(dir) = Self::config_dir() else {
                return SavedAccountsStore::default();
            };
            let path = dir.join("rc_accounts.json");
            let Ok(text) = std::fs::read_to_string(path) else {
                return SavedAccountsStore::default();
            };
            serde_json::from_str(&text).unwrap_or_default()
        }
        #[cfg(target_arch = "wasm32")]
        {
            let Some(storage) = web_sys::window()
                .and_then(|w| w.local_storage().ok())
                .flatten()
            else {
                return SavedAccountsStore::default();
            };
            let Ok(Some(text)) = storage.get_item(Self::ACCOUNTS_KEY) else {
                return SavedAccountsStore::default();
            };
            serde_json::from_str(&text).unwrap_or_default()
        }
    }

    pub fn save_accounts(store: &SavedAccountsStore) {
        let Ok(json) = serde_json::to_string_pretty(store) else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(dir) = Self::config_dir() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join("rc_accounts.json"), json);
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(storage) = web_sys::window()
                .and_then(|w| w.local_storage().ok())
                .flatten()
            {
                let _ = storage.set_item(Self::ACCOUNTS_KEY, &json);
            }
        }
    }

    pub fn set_active_account(account_id: Option<String>) {
        let mut store = Self::load_accounts();
        store.active_account_id = account_id;
        Self::save_accounts(&store);
    }

    pub fn clear_active_session() {
        let mut store = Self::load_accounts();
        if let Some(id) = store.active_account_id.clone() {
            store.clear_token(&id, true);
        } else {
            store.active_account_id = None;
        }
        Self::save_accounts(&store);
    }

    pub fn load_theme() -> crate::theme::ThemeId {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(dir) = Self::config_dir() else {
                return crate::theme::ThemeId::Dark;
            };
            let Ok(text) = std::fs::read_to_string(dir.join("ui_theme.txt")) else {
                return crate::theme::ThemeId::Dark;
            };
            crate::theme::ThemeId::from_code(&text)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let Some(storage) = web_sys::window()
                .and_then(|w| w.local_storage().ok())
                .flatten()
            else {
                return crate::theme::ThemeId::Dark;
            };
            match storage.get_item(Self::THEME_KEY).ok().flatten() {
                Some(code) => crate::theme::ThemeId::from_code(&code),
                None => crate::theme::ThemeId::Dark,
            }
        }
    }

    pub fn save_theme(theme: crate::theme::ThemeId) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(dir) = Self::config_dir() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(dir.join("ui_theme.txt"), theme.code());
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(storage) = web_sys::window()
                .and_then(|w| w.local_storage().ok())
                .flatten()
            {
                let _ = storage.set_item(Self::THEME_KEY, theme.code());
            }
        }
    }
}
