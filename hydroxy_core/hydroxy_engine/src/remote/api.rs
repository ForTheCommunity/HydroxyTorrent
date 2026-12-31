use std::{
    collections::VecDeque,
    sync::{Arc, RwLock},
};

use axum::{
    Json,
    extract::{Path, Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};

use hydroxy_config::{HydroxyConfig, RemoteConfig};
use hydroxy_storage_io::android_saf;

use crate::{
    control::{TorrentCommand, TorrentControlRegistry},
    remote::{StorageTargetApiItem, TorrentApiItem, TorrentDetailApiItem},
    stats::{stats::TorrentStatsSnapshot, stats_registry::StatsRegistry},
};

pub const MAX_ACTIVE_SESSIONS: usize = 5;

pub struct ServerState {
    pub stats: Arc<StatsRegistry>,
    pub remote_config: RemoteConfig,
    pub active_sessions: RwLock<VecDeque<String>>,
    pub torrent_controls: Arc<TorrentControlRegistry>,
    pub persist_sessions: bool,
    pub config_override: Option<HydroxyConfig>,
}

impl ServerState {
    pub fn new(
        stats: Arc<StatsRegistry>,
        remote_config: RemoteConfig,
        torrent_controls: Arc<TorrentControlRegistry>,
    ) -> Self {
        Self {
            stats,
            remote_config,
            active_sessions: RwLock::new(VecDeque::new()),
            torrent_controls,
            persist_sessions: false,
            config_override: None,
        }
    }

    pub fn new_with_persistence(
        stats: Arc<StatsRegistry>,
        remote_config: RemoteConfig,
        torrent_controls: Arc<TorrentControlRegistry>,
    ) -> Self {
        let initial_sessions = Self::load_persisted_sessions();
        Self {
            stats,
            remote_config,
            active_sessions: RwLock::new(initial_sessions),
            torrent_controls,
            persist_sessions: true,
            config_override: None,
        }
    }

    pub fn load_config(&self) -> Result<HydroxyConfig, (StatusCode, Json<serde_json::Value>)> {
        if let Some(ref cfg) = self.config_override {
            return Ok(cfg.clone());
        }
        HydroxyConfig::init().map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("Failed to load config: {}", e) })),
            )
        })
    }

    fn sessions_file_path() -> Option<std::path::PathBuf> {
        HydroxyConfig::data_dir()
            .ok()
            .map(|dir| dir.join("active_sessions.json"))
    }

    fn load_persisted_sessions() -> VecDeque<String> {
        let Some(path) = Self::sessions_file_path() else {
            return VecDeque::new();
        };
        let Ok(content) = std::fs::read_to_string(path) else {
            return VecDeque::new();
        };
        let Ok(mut list) = serde_json::from_str::<VecDeque<String>>(&content) else {
            return VecDeque::new();
        };
        while list.len() > MAX_ACTIVE_SESSIONS {
            list.pop_front();
        }
        list
    }

    fn save_persisted_sessions(&self, sessions: &VecDeque<String>) {
        if !self.persist_sessions {
            return;
        }
        if let Some(path) = Self::sessions_file_path() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string(sessions) {
                let _ = std::fs::write(&path, json);
                hydroxy_config::secure_file_permissions(&path);
            }
        }
    }

    pub fn add_session(&self, token: impl Into<String>) {
        let token = token.into();
        let mut sessions = self.active_sessions.write().unwrap();
        sessions.retain(|s| s != &token);
        while sessions.len() >= MAX_ACTIVE_SESSIONS {
            sessions.pop_front();
        }
        sessions.push_back(token);
        self.save_persisted_sessions(&sessions);
    }

    pub fn remove_session(&self, token: &str) {
        let mut sessions = self.active_sessions.write().unwrap();
        sessions.retain(|s| s != token);
        self.save_persisted_sessions(&sessions);
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct LoginPayload {
    pub username: String,
    pub password: String,
}

#[derive(Debug, serde::Serialize)]
pub struct LoginResponse {
    pub status: String,
    pub token: String,
    pub username: String,
}

pub async fn login_handler(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<LoginPayload>,
) -> Result<impl IntoResponse, (StatusCode, Json<serde_json::Value>)> {
    if !state
        .remote_config
        .verify_credentials(&payload.username, &payload.password)
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Invalid username or password" })),
        ));
    }

    let token = hydroxy_config::auth::generate_session_token();
    state.add_session(token.clone());

    let cookie_val = format!(
        "hydroxy_session={}; Path=/; Max-Age=2592000; SameSite=Lax; HttpOnly",
        token
    );

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(axum::http::header::SET_COOKIE, cookie_val.parse().unwrap());
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        "no-store".parse().unwrap(),
    );

    let body = Json(LoginResponse {
        status: "ok".into(),
        token,
        username: payload.username,
    });

    Ok((headers, body))
}

pub async fn logout_handler(
    State(state): State<Arc<ServerState>>,
    req: Request,
) -> impl IntoResponse {
    for token in extract_all_tokens(&req) {
        state.remove_session(&token);
    }

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        axum::http::header::SET_COOKIE,
        "hydroxy_session=; Path=/; Max-Age=0; SameSite=Lax; HttpOnly"
            .parse()
            .unwrap(),
    );

    (
        headers,
        Json(serde_json::json!({
            "status": "ok",
            "message": "Logged out successfully"
        })),
    )
}

pub async fn test_endpoint(
    State(state): State<Arc<ServerState>>,
    req: Request,
) -> impl IntoResponse {
    if is_authenticated(&state, &req) {
        Json(serde_json::json!({
            "status": "ok",
            "message": "Hello, from RPC Server.",
            "authenticated": true,
            "username": state.remote_config.username
        }))
    } else {
        Json(serde_json::json!({
            "status": "ok",
            "message": "Hello, from RPC Server.",
            "authenticated": false
        }))
    }
}

pub async fn auth_status_handler(
    State(state): State<Arc<ServerState>>,
) -> impl IntoResponse {
    Json(serde_json::json!({
        "authenticated": true,
        "username": state.remote_config.username
    }))
}

pub fn extract_all_tokens(req: &Request) -> Vec<String> {
    let mut tokens = Vec::new();
    let headers = req.headers();

    // Authorization: Bearer <token>
    if let Some(auth_val) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
    {
        if let Some(token) = auth_val.strip_prefix("Bearer ") {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                tokens.push(trimmed.to_string());
            }
        }
    }

    // X-Hydroxy-Token: <token>
    if let Some(token_val) = headers.get("x-hydroxy-token").and_then(|h| h.to_str().ok()) {
        let trimmed = token_val.trim();
        if !trimmed.is_empty() && !tokens.iter().any(|t| t == trimmed) {
            tokens.push(trimmed.to_string());
        }
    }

    // Cookie: hydroxy_session=<token>
    if let Some(cookie_val) = headers
        .get(axum::http::header::COOKIE)
        .and_then(|h| h.to_str().ok())
    {
        for cookie in cookie_val.split(';') {
            let cookie = cookie.trim();
            if let Some(token) = cookie.strip_prefix("hydroxy_session=") {
                let trimmed = token.trim();
                if !trimmed.is_empty() && !tokens.iter().any(|t| t == trimmed) {
                    tokens.push(trimmed.to_string());
                }
            }
        }
    }

    tokens
}

pub fn extract_token(req: &Request) -> Option<String> {
    extract_all_tokens(req).into_iter().next()
}

pub fn is_authenticated(state: &ServerState, req: &Request) -> bool {
    // Check all candidate token headers / cookies against active sessions
    let candidates = extract_all_tokens(req);
    if !candidates.is_empty() {
        let sessions = state.active_sessions.read().unwrap();
        if candidates.iter().any(|t| sessions.contains(t)) {
            return true;
        }
    }

    // Check HTTP Basic Auth (Authorization: Basic <base64>)
    if let Some(auth_val) = req
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
    {
        if let Some(basic_b64) = auth_val.strip_prefix("Basic ") {
            use base64::Engine;
            if let Ok(decoded_bytes) =
                base64::engine::general_purpose::STANDARD.decode(basic_b64.trim())
            {
                if let Ok(decoded_str) = String::from_utf8(decoded_bytes) {
                    if let Some((user, pass)) = decoded_str.split_once(':') {
                        if state.remote_config.verify_credentials(user, pass) {
                            return true;
                        }
                    }
                }
            }
        }
    }

    false
}

pub async fn auth_middleware(
    State(state): State<Arc<ServerState>>,
    request: Request,
    next: Next,
) -> Response {
    if is_authenticated(&state, &request) {
        next.run(request).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "Unauthorized" })),
        )
            .into_response()
    }
}

pub async fn get_torrents(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    let snapshots = state.stats.snapshot_all();
    let items: Vec<TorrentApiItem> = snapshots.into_iter().map(snapshot_to_api_item).collect();
    Json(items)
}

async fn ensure_storages_cached(state: &ServerState) -> Vec<StorageTargetApiItem> {
    if let Some(cached) = state.stats.snapshot_storages() {
        return cached;
    }

    let config = match state.load_config() {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };

    let mut initial = Vec::with_capacity(config.storage_config.len());
    for storage in &config.storage_config {
        let max_depth = if storage.watch_directory_max_depth == 0 {
            3
        } else {
            storage.watch_directory_max_depth
        };
        let mut categories = hydroxy_storage_io::TorrentDirData::scan_categories(
            &storage.watch_directory,
            max_depth.max(1),
        )
        .await
        .unwrap_or_default();
        categories.sort();
        categories.dedup();

        initial.push(StorageTargetApiItem {
            name: storage.name.clone(),
            watch_directory: storage.watch_directory.clone(),
            download_directory: storage.download_directory.clone(),
            temp_directory: storage.temp_directory.clone(),
            max_depth,
            categories,
        });
    }

    state.stats.set_storages(initial.clone());
    initial
}

pub async fn get_storages(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    let mut storages = ensure_storages_cached(&state).await;
    let active_snapshots = state.stats.snapshot_all();

    for storage in &mut storages {
        for snap in &active_snapshots {
            let snap_storage = if snap.storage.is_empty() {
                "default"
            } else {
                snap.storage.as_str()
            };
            if snap_storage == storage.name {
                let cat = snap.category.trim();
                if !cat.is_empty() && !storage.categories.iter().any(|c| c == cat) {
                    storage.categories.push(cat.to_string());
                }
            }
        }
        storage.categories.sort();
        storage.categories.dedup();
    }

    Json(storages)
}

pub async fn get_torrent_detail(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
) -> Result<Json<TorrentDetailApiItem>, StatusCode> {
    if let Some(snap) = state.stats.snapshot_torrent(&info_hash) {
        let peer_list = state.stats.snapshot_peers(&info_hash);
        let trackers = state.stats.snapshot_trackers(&info_hash);
        let files = state.stats.snapshot_files(&info_hash);
        let bitfield = state.stats.snapshot_bitfield(&info_hash);
        use base64::Engine;
        let pieces = base64::engine::general_purpose::STANDARD.encode(&bitfield);
        let is_complete = snap.total_pieces > 0 && snap.completed_pieces >= snap.total_pieces;
        let progress = if snap.custom_status.as_deref() == Some("checking") {
            snap.checking_progress.unwrap_or(0.0).clamp(0.0, 1.0)
        } else if snap.total_pieces > 0 {
            (snap.completed_pieces as f64 / snap.total_pieces as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let status = if let Some(ref s) = snap.custom_status {
            s.clone()
        } else if is_complete {
            "seeding".to_string()
        } else {
            "downloading".to_string()
        };
        let downloaded = if is_complete {
            snap.total_bytes
        } else {
            snap.downloaded_bytes.min(snap.total_bytes)
        };

        Ok(Json(TorrentDetailApiItem {
            info_hash: snap.info_hash,
            name: snap.name,
            storage: snap.storage,
            category: snap.category,
            size: snap.total_bytes,
            downloaded,
            uploaded: snap.uploaded_bytes,
            progress,
            status,
            download_speed: snap.download_speed,
            upload_speed: snap.upload_speed,
            peers: snap.active_peers,
            total_pieces: snap.total_pieces,
            completed_pieces: snap.completed_pieces,
            sequential: snap.sequential,
            super_seeding: snap.super_seeding,
            max_download_speed_kbps: snap.max_download_speed_kbps,
            max_upload_speed_kbps: snap.max_upload_speed_kbps,
            max_peers: snap.max_peers,
            pieces,
            peer_list,
            trackers,
            files,
        }))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

pub async fn pause_torrent(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, StatusCode> {
    if state
        .torrent_controls
        .send_command(&info_hash, TorrentCommand::Pause)
        .await
    {
        state
            .stats
            .set_status(&info_hash, Some("paused".to_string()));
        Ok(Json(serde_json::json!({
            "status": "ok",
            "message": format!("Torrent {} paused", info_hash)
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

pub async fn resume_torrent(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, StatusCode> {
    if state
        .torrent_controls
        .send_command(&info_hash, TorrentCommand::Resume)
        .await
    {
        state.stats.set_status(&info_hash, None);
        Ok(Json(serde_json::json!({
            "status": "ok",
            "message": format!("Torrent {} resumed", info_hash)
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

pub async fn recheck_torrent(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, StatusCode> {
    if state
        .torrent_controls
        .send_command(&info_hash, TorrentCommand::Recheck)
        .await
    {
        Ok(Json(serde_json::json!({
            "status": "ok",
            "message": format!("Torrent {} recheck started", info_hash)
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

pub async fn reannounce_torrent(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
) -> Result<impl IntoResponse, StatusCode> {
    if state
        .torrent_controls
        .send_command(&info_hash, TorrentCommand::Reannounce)
        .await
    {
        Ok(Json(serde_json::json!({
            "status": "ok",
            "message": format!("Torrent {} reannounce started", info_hash)
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct SequentialPayload {
    pub sequential: bool,
}

pub async fn set_sequential_download(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<SequentialPayload>,
) -> Result<impl IntoResponse, StatusCode> {
    if state
        .torrent_controls
        .send_command(
            &info_hash,
            TorrentCommand::SetSequential(payload.sequential),
        )
        .await
    {
        state.stats.set_sequential(&info_hash, payload.sequential);
        Ok(Json(serde_json::json!({
            "status": "ok",
            "message": format!("Torrent {} sequential set to {}", info_hash, payload.sequential),
            "sequential": payload.sequential
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct SuperSeedingPayload {
    pub super_seeding: bool,
}

pub async fn set_super_seeding(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<SuperSeedingPayload>,
) -> Result<impl IntoResponse, StatusCode> {
    if state
        .torrent_controls
        .send_command(
            &info_hash,
            TorrentCommand::SetSuperSeeding(payload.super_seeding),
        )
        .await
    {
        state
            .stats
            .set_super_seeding(&info_hash, payload.super_seeding);
        Ok(Json(serde_json::json!({
            "status": "ok",
            "message": format!("Torrent {} super_seeding set to {}", info_hash, payload.super_seeding),
            "super_seeding": payload.super_seeding
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct TorrentLimitsPayload {
    #[serde(default)]
    pub max_download_speed_kbps: u64,
    #[serde(default)]
    pub max_upload_speed_kbps: u64,
    #[serde(default)]
    pub max_peers: usize,
}

pub async fn set_torrent_limits_handler(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<TorrentLimitsPayload>,
) -> Result<impl IntoResponse, StatusCode> {
    if state
        .torrent_controls
        .send_command(
            &info_hash,
            TorrentCommand::SetLimits {
                max_download_speed_kbps: payload.max_download_speed_kbps,
                max_upload_speed_kbps: payload.max_upload_speed_kbps,
                max_peers: payload.max_peers,
            },
        )
        .await
    {
        state.stats.set_limits(
            &info_hash,
            payload.max_download_speed_kbps,
            payload.max_upload_speed_kbps,
            payload.max_peers,
        );
        Ok(Json(serde_json::json!({
            "status": "ok",
            "message": format!("Torrent {} limits updated", info_hash),
            "max_download_speed_kbps": payload.max_download_speed_kbps,
            "max_upload_speed_kbps": payload.max_upload_speed_kbps,
            "max_peers": payload.max_peers
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct FilePriorityUpdate {
    pub id: usize,
    pub priority: u8,
}

#[derive(Debug, serde::Deserialize)]
pub struct FilePrioritiesPayload {
    pub priorities: Vec<FilePriorityUpdate>,
}

pub async fn set_file_priorities_handler(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<FilePrioritiesPayload>,
) -> Result<impl IntoResponse, StatusCode> {
    if payload.priorities.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let updates: Vec<(usize, u8)> = payload
        .priorities
        .into_iter()
        .map(|u| (u.id, hydroxy_state::limit_file_priority(u.priority)))
        .collect();

    if state
        .torrent_controls
        .send_command(&info_hash, TorrentCommand::SetFilePriorities(updates))
        .await
    {
        Ok(Json(serde_json::json!({
            "status": "ok",
            "message": format!("Updated file priorities for torrent {}", info_hash)
        })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

#[derive(Debug, Default, serde::Deserialize)]
pub struct RemoveTorrentPayload {
    #[serde(default)]
    pub delete_files: bool,
}

pub async fn remove_dottorrent_from_dir(dir: &std::path::Path, target_info_hash: &str) {
    if android_saf::is_saf_path_ref(dir) {
        let dir_str = dir.to_string_lossy().to_string();
        let saf_entries =
            match tokio::task::spawn_blocking(move || android_saf::saf_list_dir(&dir_str)).await {
                Ok(Ok(e)) => e,
                _ => return,
            };

        let base_str = dir.to_string_lossy();
        for entry in saf_entries {
            let child_str = android_saf::join_saf_path(&base_str, &entry.name);
            let child_path = std::path::PathBuf::from(&child_str);
            if entry.is_dir {
                Box::pin(remove_dottorrent_from_dir(&child_path, target_info_hash)).await;
            } else if child_path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("torrent"))
                .unwrap_or(false)
            {
                let name_matches = entry
                    .name
                    .to_ascii_lowercase()
                    .contains(&target_info_hash.to_ascii_lowercase());
                let mut content_matches = false;
                let read_path = child_str.clone();
                if let Ok(Ok(data)) =
                    tokio::task::spawn_blocking(move || android_saf::saf_read_bytes(&read_path))
                        .await
                {
                    if let Ok(info) =
                        hydroxy_utils::torrent_info::TorrentInfo::parse_torrent_file(data)
                    {
                        let ih = hydroxy_utils::torrent_info::OtherInfos::to_sha1(
                            &info.other_infos.info_hash,
                        );
                        if ih.eq_ignore_ascii_case(target_info_hash) {
                            content_matches = true;
                        }
                    }
                }
                if name_matches || content_matches {
                    tracing::info!("Removing SAF dottorrent file: {}", child_str);
                    let del_path = child_str.clone();
                    let _ = tokio::task::spawn_blocking(move || android_saf::saf_delete(&del_path))
                        .await;
                }
            }
        }
        return;
    }

    if !dir.exists() {
        return;
    }
    let mut read_dir = match tokio::fs::read_dir(dir).await {
        Ok(rd) => rd,
        Err(_) => return,
    };

    while let Ok(Some(entry)) = read_dir.next_entry().await {
        let path = entry.path();
        if path.is_dir() {
            Box::pin(remove_dottorrent_from_dir(&path, target_info_hash)).await;
        } else if path.is_file() {
            let ext_opt = path.extension().and_then(|ext| ext.to_str());
            let is_torrent = ext_opt
                .map(|ext| ext.eq_ignore_ascii_case("torrent"))
                .unwrap_or(false);
            let is_magnet = ext_opt
                .map(|ext| ext.eq_ignore_ascii_case("magnet"))
                .unwrap_or(false);

            if is_torrent || is_magnet {
                let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let name_matches = file_name
                    .to_ascii_lowercase()
                    .contains(&target_info_hash.to_ascii_lowercase());
                let mut content_matches = false;
                if is_torrent {
                    if let Ok(data) = tokio::fs::read(&path).await {
                        if let Ok(info) =
                            hydroxy_utils::torrent_info::TorrentInfo::parse_torrent_file(data)
                        {
                            let ih = hydroxy_utils::torrent_info::OtherInfos::to_sha1(
                                &info.other_infos.info_hash,
                            );
                            if ih.eq_ignore_ascii_case(target_info_hash) {
                                content_matches = true;
                            }
                        }
                    }
                } else if is_magnet {
                    if let Ok(text) = tokio::fs::read_to_string(&path).await {
                        if let Ok(spec) = hydroxy_utils::magnet::MagnetFileSpec::parse(&text) {
                            if spec
                                .magnet
                                .info_hash_hex()
                                .eq_ignore_ascii_case(target_info_hash)
                            {
                                content_matches = true;
                            }
                        }
                    }
                }
                if name_matches || content_matches {
                    tracing::info!("Removing watch file: {:?}", path);
                    let _ = tokio::fs::remove_file(&path).await;
                }
            }
        }
    }
}

pub async fn remove_state_file(state_dir: &std::path::Path, info_hash: &str) {
    let variations = [
        state_dir.join(format!("{}.hot_state", info_hash)),
        state_dir.join(format!("{}.hot_state", info_hash.to_ascii_lowercase())),
        state_dir.join(format!("{}.hot_state", info_hash.to_ascii_uppercase())),
    ];
    for p in &variations {
        if android_saf::is_saf_path_ref(p) {
            let del = p.to_string_lossy().to_string();
            let _ = tokio::task::spawn_blocking(move || {
                if android_saf::saf_exists(&del) {
                    tracing::info!("Removing SAF state file: {}", del);
                    let _ = android_saf::saf_delete(&del);
                }
            })
            .await;
        } else if p.exists() {
            tracing::info!("Removing state file: {:?}", p);
            let _ = tokio::fs::remove_file(p).await;
        }
    }
}

pub async fn remove_downloaded_content(
    download_dir: &std::path::Path,
    category: &str,
    name: &str,
    file_paths: &[String],
) {
    // If individual file paths were recorded, delete them
    for fp in file_paths {
        if android_saf::is_saf_path(fp) {
            let del = fp.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = android_saf::saf_delete(&del);
            })
            .await;
        } else {
            let p = std::path::Path::new(fp);
            if p.exists() && p.is_file() {
                tracing::info!("Removing downloaded file: {:?}", p);
                let _ = tokio::fs::remove_file(p).await;
            }
            let part_fp = format!(
                "{}{}",
                fp,
                hydroxy_storage_io::file_region::INCOMPLETE_FILE_SUFFIX
            );
            let part_p = std::path::Path::new(&part_fp);
            if part_p.exists() && part_p.is_file() {
                tracing::info!("Removing incomplete downloaded file: {:?}", part_p);
                let _ = tokio::fs::remove_file(part_p).await;
            }
        }
    }

    // Check {download_dir}/{category}/{name}
    if !name.is_empty() {
        let root_dir = if category.is_empty() || category == "." {
            download_dir.to_path_buf()
        } else {
            download_dir.join(category)
        };
        let content_path = root_dir.join(name);
        if android_saf::is_saf_path_ref(&content_path) {
            let del = content_path.to_string_lossy().to_string();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = android_saf::saf_delete(&del);
            })
            .await;
        } else if content_path.exists() {
            if content_path.is_dir() {
                tracing::info!("Removing downloaded directory: {:?}", content_path);
                let _ = tokio::fs::remove_dir_all(&content_path).await;
            } else if content_path.is_file() {
                tracing::info!("Removing downloaded file: {:?}", content_path);
                let _ = tokio::fs::remove_file(&content_path).await;
            }
        }
        let part_content_path = root_dir.join(format!(
            "{}{}",
            name,
            hydroxy_storage_io::file_region::INCOMPLETE_FILE_SUFFIX
        ));
        if !android_saf::is_saf_path_ref(&part_content_path) && part_content_path.is_file() {
            tracing::info!(
                "Removing incomplete downloaded file: {:?}",
                part_content_path
            );
            let _ = tokio::fs::remove_file(&part_content_path).await;
        }

        // Also check directly under download_dir in case category was not set or changed
        let direct_path = download_dir.join(name);
        if android_saf::is_saf_path_ref(&direct_path) {
            let del = direct_path.to_string_lossy().to_string();
            let _ = tokio::task::spawn_blocking(move || {
                let _ = android_saf::saf_delete(&del);
            })
            .await;
        } else if direct_path.exists() {
            if direct_path.is_dir() {
                tracing::info!("Removing downloaded directory: {:?}", direct_path);
                let _ = tokio::fs::remove_dir_all(&direct_path).await;
            } else if direct_path.is_file() {
                tracing::info!("Removing downloaded file: {:?}", direct_path);
                let _ = tokio::fs::remove_file(&direct_path).await;
            }
        }
        let part_direct_path = download_dir.join(format!(
            "{}{}",
            name,
            hydroxy_storage_io::file_region::INCOMPLETE_FILE_SUFFIX
        ));
        if !android_saf::is_saf_path_ref(&part_direct_path) && part_direct_path.is_file() {
            tracing::info!(
                "Removing incomplete downloaded file: {:?}",
                part_direct_path
            );
            let _ = tokio::fs::remove_file(&part_direct_path).await;
        }
    }
}

pub async fn remove_torrent(
    Path(info_hash): Path<String>,
    State(state): State<Arc<ServerState>>,
    payload: Option<Json<RemoveTorrentPayload>>,
) -> Result<impl IntoResponse, StatusCode> {
    let delete_files = payload.map(|p| p.delete_files).unwrap_or(false);

    let torrent_snap = state.stats.snapshot_torrent(&info_hash);
    let file_stats = state.stats.snapshot_files(&info_hash);
    let file_paths: Vec<String> = file_stats.into_iter().map(|f| f.path).collect();

    // Stop active task workers if running
    if state
        .torrent_controls
        .send_command(&info_hash, TorrentCommand::Remove)
        .await
    {
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
    }

    // Remove state file from state directory
    if let Ok(state_dir) = HydroxyConfig::state_dir() {
        remove_state_file(&state_dir, &info_hash).await;
    }

    // Remove dottorrent file and downloaded content across storage targets
    if let Ok(config) = HydroxyConfig::init() {
        let storage_name = torrent_snap
            .as_ref()
            .map(|s| s.storage.as_str())
            .unwrap_or("");
        let category = torrent_snap
            .as_ref()
            .map(|s| s.category.as_str())
            .unwrap_or("");
        let name = torrent_snap.as_ref().map(|s| s.name.as_str()).unwrap_or("");

        let matching_storages: Vec<&hydroxy_config::StorageConfig> =
            if let Some(st) = config.get_storage(storage_name) {
                vec![st]
            } else {
                config.storage_config.iter().collect()
            };

        for storage in matching_storages {
            let watch_dir = std::path::PathBuf::from(&storage.watch_directory);
            remove_dottorrent_from_dir(&watch_dir, &info_hash).await;

            if delete_files {
                let download_dir = std::path::PathBuf::from(&storage.download_directory);
                remove_downloaded_content(&download_dir, category, name, &file_paths).await;

                if let Some(ref temp_dir_str) = storage.temp_directory {
                    if !temp_dir_str.trim().is_empty() {
                        let temp_dir = std::path::PathBuf::from(temp_dir_str);
                        remove_downloaded_content(&temp_dir, category, name, &file_paths).await;
                    }
                }
            }
        }
    }

    // Unregister from stats and control registry
    let removed_name = torrent_snap
        .as_ref()
        .map(|s| s.name.as_str())
        .unwrap_or("Unknown");
    state.stats.unregister_torrent(&info_hash);
    state.torrent_controls.unregister(&info_hash);

    tracing::info!(
        target: "major",
        "Torrent removed: '{}' ({}) [delete_files: {}]",
        removed_name,
        info_hash,
        delete_files
    );

    Ok(Json(serde_json::json!({
        "status": "ok",
        "message": format!("Torrent {} removed", info_hash),
        "deleted_files": delete_files
    })))
}

fn snapshot_to_api_item(snap: TorrentStatsSnapshot) -> TorrentApiItem {
    let is_complete = snap.total_pieces > 0 && snap.completed_pieces >= snap.total_pieces;
    let progress = if snap.custom_status.as_deref() == Some("checking") {
        snap.checking_progress.unwrap_or(0.0).clamp(0.0, 1.0)
    } else if snap.total_pieces > 0 {
        (snap.completed_pieces as f64 / snap.total_pieces as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let status = if let Some(ref s) = snap.custom_status {
        s.clone()
    } else if is_complete {
        "seeding".to_string()
    } else {
        "downloading".to_string()
    };
    let downloaded = if is_complete {
        snap.total_bytes
    } else {
        snap.downloaded_bytes.min(snap.total_bytes)
    };

    TorrentApiItem {
        info_hash: snap.info_hash,
        name: snap.name,
        storage: snap.storage,
        category: snap.category,
        size: snap.total_bytes,
        downloaded,
        uploaded: snap.uploaded_bytes,
        progress,
        status,
        download_speed: snap.download_speed,
        upload_speed: snap.upload_speed,
        peers: snap.active_peers,
        total_pieces: snap.total_pieces,
        completed_pieces: snap.completed_pieces,
        sequential: snap.sequential,
        super_seeding: snap.super_seeding,
        max_download_speed_kbps: snap.max_download_speed_kbps,
        max_upload_speed_kbps: snap.max_upload_speed_kbps,
        max_peers: snap.max_peers,
    }
}

#[derive(Debug, Default, serde::Deserialize)]
pub struct MinorLogsQuery {
    #[serde(default)]
    pub sub_id: String,
}

pub async fn get_logs() -> Result<Json<serde_json::Value>, StatusCode> {
    let log_path = match HydroxyConfig::log_file_path() {
        Ok(p) => p,
        Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
    };

    if !log_path.exists() {
        return Ok(Json(serde_json::json!({
            "logs": "No logs recorded yet."
        })));
    }

    match read_log_tail(&log_path, 128 * 1024, 500).await {
        Ok(trimmed) => Ok(Json(serde_json::json!({
            "logs": trimmed
        }))),
        Err(e) => Ok(Json(serde_json::json!({
            "logs": format!("Error reading log file: {}", e)
        }))),
    }
}

pub async fn get_minor_logs(
    axum::extract::Query(query): axum::extract::Query<MinorLogsQuery>,
) -> Json<serde_json::Value> {
    let lines = crate::log_broadcast::poll_minor_logs(&query.sub_id);
    Json(serde_json::json!({
        "logs": lines
    }))
}

pub async fn unsubscribe_minor_logs(
    axum::extract::Query(query): axum::extract::Query<MinorLogsQuery>,
) -> Json<serde_json::Value> {
    crate::log_broadcast::unsubscribe_minor_logs(&query.sub_id);
    Json(serde_json::json!({
        "status": "ok"
    }))
}

pub async fn read_log_tail(
    log_path: &std::path::Path,
    max_bytes: u64,
    max_lines: usize,
) -> std::io::Result<String> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    let mut file = tokio::fs::File::open(log_path).await?;
    let file_len = file.metadata().await?.len();
    let seek_offset = file_len.saturating_sub(max_bytes);
    if seek_offset > 0 {
        file.seek(std::io::SeekFrom::Start(seek_offset)).await?;
    }

    let to_read = (file_len - seek_offset) as usize;
    let mut buf = Vec::with_capacity(to_read);
    file.take(max_bytes).read_to_end(&mut buf).await?;

    let content = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = content.lines().collect();
    // If we seeked into the middle of the file, drop the first potentially partial line
    if seek_offset > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let start = lines.len().saturating_sub(max_lines);
    Ok(lines[start..].join("\n"))
}

pub async fn shutdown_daemon(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    tracing::info!(target: "major", "Daemon shutdown requested via RPC API...");
    let controls = Arc::clone(&state.torrent_controls);
    tokio::spawn(async move {
        let pending = controls
            .shutdown_and_wait(tokio::time::Duration::from_secs(10))
            .await;
        if pending == 0 {
            tracing::info!(target: "major", "All torrent tasks safely saved and closed via RPC shutdown.");
        } else {
            tracing::warn!(target: "major", "RPC shutdown timed out with {} torrent tasks still pending.", pending);
        }
        std::process::exit(0);
    });

    Json(serde_json::json!({
        "status": "ok",
        "message": "Hydroxy Torrent daemon is shutting down..."
    }))
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SystemStats {
    pub system_total_bytes: u64,
    pub system_used_bytes: u64,
    pub process_rss_bytes: u64,
    pub dht_enabled: bool,
    pub dht_port: u16,
    pub dht_nodes: usize,
    pub dht_good_nodes: usize,
}

pub async fn get_system_stats(State(state): State<Arc<ServerState>>) -> impl IntoResponse {
    let mut total_bytes = 0u64;
    let mut available_bytes = 0u64;
    let mut process_rss_bytes = 0u64;

    #[cfg(target_os = "linux")]
    {
        if let Ok(meminfo) = tokio::fs::read_to_string("/proc/meminfo").await {
            for line in meminfo.lines() {
                if let Some(rest) = line.strip_prefix("MemTotal:") {
                    if let Some(val_str) = rest.trim().split_whitespace().next() {
                        if let Ok(kb) = val_str.parse::<u64>() {
                            total_bytes = kb * 1024;
                        }
                    }
                } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                    if let Some(val_str) = rest.trim().split_whitespace().next() {
                        if let Ok(kb) = val_str.parse::<u64>() {
                            available_bytes = kb * 1024;
                        }
                    }
                }
            }
        }

        if let Ok(status) = tokio::fs::read_to_string("/proc/self/status").await {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    if let Some(val_str) = rest.trim().split_whitespace().next() {
                        if let Ok(kb) = val_str.parse::<u64>() {
                            process_rss_bytes = kb * 1024;
                        }
                    }
                    break;
                }
            }
        }
    }

    let used_bytes = total_bytes.saturating_sub(available_bytes);
    let (dht_enabled, dht_port, dht_nodes, dht_good_nodes) = state.stats.snapshot_dht();

    Json(SystemStats {
        system_total_bytes: total_bytes,
        system_used_bytes: used_bytes,
        process_rss_bytes,
        dht_enabled,
        dht_port,
        dht_nodes,
        dht_good_nodes,
    })
}

fn resolve_storage_target<'a>(
    config: &'a HydroxyConfig,
    requested_storage: &str,
) -> Result<&'a hydroxy_config::StorageConfig, (StatusCode, Json<serde_json::Value>)> {
    let trimmed = requested_storage.trim();
    let target = if trimmed.is_empty() {
        config.default_storage()
    } else {
        config.get_storage(trimmed).or_else(|| {
            if trimmed == "default" {
                config.default_storage()
            } else {
                None
            }
        })
    };

    target.ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": format!("Storage target '{}' not found in configuration", trimmed)
            })),
        )
    })
}

async fn ensure_reflected_category_dirs(
    storage: &hydroxy_config::StorageConfig,
    clean_category: &str,
) -> Result<(std::path::PathBuf, std::path::PathBuf), (StatusCode, Json<serde_json::Value>)> {
    let watch_cat_dir = std::path::Path::new(&storage.watch_directory).join(clean_category);
    let dl_cat_dir = std::path::Path::new(&storage.download_directory).join(clean_category);

    tokio::fs::create_dir_all(&watch_cat_dir)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "error": format!("Failed to create category in watch directory: {}", e)
                })),
            )
        })?;

    tokio::fs::create_dir_all(&dl_cat_dir).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": format!("Failed to create reflected category in download directory: {}", e)
            })),
        )
    })?;

    if let Some(ref temp_base) = storage.temp_directory {
        let trimmed = temp_base.trim();
        if !trimmed.is_empty() {
            let _ =
                tokio::fs::create_dir_all(std::path::Path::new(trimmed).join(clean_category)).await;
        }
    }

    Ok((watch_cat_dir, dl_cat_dir))
}

#[derive(Debug, serde::Deserialize)]
pub struct CreateCategoryPayload {
    #[serde(default)]
    pub storage: String,
    pub category: String,
}

pub async fn create_category_handler(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<CreateCategoryPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let config = state.load_config()?;
    let storage = resolve_storage_target(&config, &payload.storage)?;
    let max_depth = if storage.watch_directory_max_depth == 0 {
        3
    } else {
        storage.watch_directory_max_depth
    };

    let clean_category = hydroxy_storage_io::sanitize_category_path(&payload.category, max_depth)
        .map_err(|msg| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg })),
        )
    })?;

    ensure_reflected_category_dirs(storage, &clean_category).await?;
    let _ = ensure_storages_cached(&state).await;
    state
        .stats
        .upsert_storage_category(&storage.name, &clean_category);
    state.torrent_controls.trigger_watch_scan();

    tracing::info!(
        target: "major",
        "Category created: '{}' [storage: '{}']",
        clean_category,
        storage.name
    );

    Ok(Json(serde_json::json!({
        "status": "ok",
        "storage": storage.name,
        "category": clean_category
    })))
}

#[derive(Debug, Default, serde::Deserialize)]
pub struct DeleteCategoryPayload {
    #[serde(default)]
    pub storage: String,
    pub category: String,
    #[serde(default)]
    pub remove_torrents: bool,
    #[serde(default)]
    pub delete_files: bool,
}

pub async fn delete_category_handler(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<DeleteCategoryPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let config = state.load_config()?;
    let storage = resolve_storage_target(&config, &payload.storage)?;

    let clean_category = hydroxy_storage_io::sanitize_category_path(&payload.category, usize::MAX)
        .map_err(|msg| {
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
        })?;

    let prefix = format!("{}/", clean_category);
    let matching_torrents: Vec<TorrentStatsSnapshot> = state
        .stats
        .snapshot_all()
        .into_iter()
        .filter(|s| {
            let st = if s.storage.is_empty() {
                "default"
            } else {
                s.storage.as_str()
            };
            st == storage.name && (s.category == clean_category || s.category.starts_with(&prefix))
        })
        .collect();

    if !matching_torrents.is_empty() && !payload.remove_torrents {
        return Err((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": format!(
                    "Category '{}' contains {} active torrent(s). Confirm removal of torrents in this category.",
                    clean_category,
                    matching_torrents.len()
                ),
                "active_torrents": matching_torrents.len()
            })),
        ));
    }

    let state_dir_opt = HydroxyConfig::state_dir().ok();
    for snap in &matching_torrents {
        let ih = &snap.info_hash;
        let file_stats = state.stats.snapshot_files(ih);
        let file_paths: Vec<String> = file_stats.into_iter().map(|f| f.path).collect();

        if state
            .torrent_controls
            .send_command(ih, TorrentCommand::Remove)
            .await
        {
            tokio::time::sleep(tokio::time::Duration::from_millis(30)).await;
        }
        if let Some(ref sd) = state_dir_opt {
            remove_state_file(sd, ih).await;
        }
        if payload.delete_files {
            let dl_dir = std::path::PathBuf::from(&storage.download_directory);
            remove_downloaded_content(&dl_dir, &snap.category, &snap.name, &file_paths).await;
            if let Some(ref tmp_str) = storage.temp_directory {
                if !tmp_str.trim().is_empty() {
                    let tmp_dir = std::path::PathBuf::from(tmp_str);
                    remove_downloaded_content(&tmp_dir, &snap.category, &snap.name, &file_paths)
                        .await;
                }
            }
        }
        state.stats.unregister_torrent(ih);
        state.torrent_controls.unregister(ih);
    }

    let watch_cat_dir = std::path::Path::new(&storage.watch_directory).join(&clean_category);
    if watch_cat_dir.exists() {
        let _ = tokio::fs::remove_dir_all(&watch_cat_dir).await;
    }

    let dl_cat_dir = std::path::Path::new(&storage.download_directory).join(&clean_category);
    if dl_cat_dir.exists() {
        if payload.delete_files {
            let _ = tokio::fs::remove_dir_all(&dl_cat_dir).await;
        } else {
            // Remove reflected directory only if empty so user files are preserved
            let _ = tokio::fs::remove_dir(&dl_cat_dir).await;
        }
    }

    if let Some(ref tmp_str) = storage.temp_directory {
        let trimmed = tmp_str.trim();
        if !trimmed.is_empty() {
            let tmp_cat_dir = std::path::Path::new(trimmed).join(&clean_category);
            if tmp_cat_dir.exists() {
                if payload.delete_files {
                    let _ = tokio::fs::remove_dir_all(&tmp_cat_dir).await;
                } else {
                    let _ = tokio::fs::remove_dir(&tmp_cat_dir).await;
                }
            }
        }
    }

    state
        .stats
        .remove_storage_category(&storage.name, &clean_category);
    state.torrent_controls.trigger_watch_scan();

    tracing::info!(
        target: "major",
        "Category deleted: '{}' [storage: '{}', removed_torrents: {}, delete_files: {}]",
        clean_category,
        storage.name,
        matching_torrents.len(),
        payload.delete_files
    );

    Ok(Json(serde_json::json!({
        "status": "ok",
        "storage": storage.name,
        "category": clean_category,
        "removed_torrents": matching_torrents.len(),
        "deleted_files": payload.delete_files
    })))
}

#[derive(Debug, serde::Deserialize)]
pub struct AddMagnetPayload {
    pub magnet: String,
    #[serde(default)]
    pub storage: String,
    pub category: String,
    #[serde(default)]
    pub sequential: bool,
}

pub async fn add_magnet_handler(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<AddMagnetPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let config = state.load_config()?;
    let storage = resolve_storage_target(&config, &payload.storage)?;
    let max_depth = if storage.watch_directory_max_depth == 0 {
        3
    } else {
        storage.watch_directory_max_depth
    };

    let clean_category = hydroxy_storage_io::sanitize_category_path(&payload.category, max_depth)
        .map_err(|msg| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg })),
        )
    })?;

    let lines: Vec<&str> = payload
        .magnet
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Magnet URI is required" })),
        ));
    }

    let mut parsed_magnets = Vec::with_capacity(lines.len());
    for line in lines {
        let parsed = hydroxy_utils::magnet::MagnetUri::parse(line).map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": e.to_string() })),
            )
        })?;
        if !parsed_magnets
            .iter()
            .any(|m: &hydroxy_utils::magnet::MagnetUri| m.info_hash == parsed.info_hash)
        {
            parsed_magnets.push(parsed);
        }
    }

    let (watch_cat_dir, _) = ensure_reflected_category_dirs(storage, &clean_category).await?;

    let mut added_hashes = Vec::new();
    let mut skipped_duplicates = Vec::new();

    for magnet in parsed_magnets {
        let ih_hex = magnet.info_hash_hex();
        if state.stats.snapshot_torrent(&ih_hex).is_some() {
            skipped_duplicates.push(ih_hex);
            continue;
        }

        let spec = hydroxy_utils::magnet::MagnetFileSpec {
            magnet,
            sequential: payload.sequential,
            paused: false,
        };
        let stub_path = watch_cat_dir.join(format!("{}.magnet", ih_hex));
        let tmp_path = watch_cat_dir.join(format!(".{}.magnet.tmp", ih_hex));
        tokio::fs::write(&tmp_path, spec.to_file_content())
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": format!("Failed to write magnet file: {}", e)
                    })),
                )
            })?;
        tokio::fs::rename(&tmp_path, &stub_path)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": format!("Failed to finalize magnet file: {}", e)
                    })),
                )
            })?;

        added_hashes.push(ih_hex);
    }

    let _ = ensure_storages_cached(&state).await;
    state
        .stats
        .upsert_storage_category(&storage.name, &clean_category);

    if !added_hashes.is_empty() {
        state.torrent_controls.trigger_watch_scan();
        // Wait briefly so the new magnet task registers in StatsRegistry before UI polls
        let first_ih = &added_hashes[0];
        for _ in 0..15 {
            if state.stats.snapshot_torrent(first_ih).is_some() {
                break;
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(20)).await;
        }
    }

    Ok(Json(serde_json::json!({
        "status": "ok",
        "storage": storage.name,
        "category": clean_category,
        "added": added_hashes,
        "duplicates": skipped_duplicates
    })))
}

#[derive(Debug, serde::Deserialize)]
pub struct FetchMagnetMetadataPayload {
    pub magnet_uri: String,
    #[serde(default = "default_magnet_metadata_timeout")]
    pub timeout_secs: u64,
}

fn default_magnet_metadata_timeout() -> u64 {
    30
}

pub async fn fetch_magnet_metadata_handler(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<FetchMagnetMetadataPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let dht_handle = state.torrent_controls.dht_handle();
    let (name, torrent_bytes) = crate::ut_metadata::fetch_magnet_metadata_bytes(
        &payload.magnet_uri,
        dht_handle,
        payload.timeout_secs,
    )
    .await
    .map_err(|msg| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg })),
        )
    })?;

    use base64::Engine;
    let torrent_base64 = base64::engine::general_purpose::STANDARD.encode(&torrent_bytes);

    Ok(Json(serde_json::json!({
        "status": "ok",
        "name": name,
        "torrent_base64": torrent_base64,
    })))
}

#[derive(Debug, serde::Deserialize)]
pub struct UploadTorrentPayload {
    #[serde(default)]
    pub filename: String,
    pub torrent_base64: String,
    #[serde(default)]
    pub storage: String,
    pub category: String,
    #[serde(default)]
    pub sequential: bool,
    #[serde(default)]
    pub file_priorities: Option<Vec<u8>>,
}

pub async fn upload_torrent_handler(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<UploadTorrentPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    const MAX_TORRENT_B64_LEN: usize = 44 * 1024 * 1024; // ~32 MiB raw .torrent cap
    if payload.torrent_base64.len() > MAX_TORRENT_B64_LEN {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(serde_json::json!({ "error": ".torrent file exceeds 32 MiB limit" })),
        ));
    }

    let config = state.load_config()?;
    let storage = resolve_storage_target(&config, &payload.storage)?;
    let max_depth = if storage.watch_directory_max_depth == 0 {
        3
    } else {
        storage.watch_directory_max_depth
    };

    let clean_category = hydroxy_storage_io::sanitize_category_path(&payload.category, max_depth)
        .map_err(|msg| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": msg })),
        )
    })?;

    use base64::Engine;
    let raw_bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.torrent_base64.trim())
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": format!("Invalid base64 torrent data: {}", e) })),
            )
        })?;

    let torrent_info = hydroxy_utils::torrent_info::TorrentInfo::parse_torrent_file(
        raw_bytes.clone(),
    )
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
    })?;
    torrent_info.validate_paths().map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
    })?;

    let ih_hex =
        hydroxy_utils::torrent_info::OtherInfos::to_sha1(&torrent_info.other_infos.info_hash);
    if state.stats.snapshot_torrent(&ih_hex).is_some() {
        return Err((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": format!("Torrent '{}' ({}) is already active", torrent_info.info.name, ih_hex),
                "info_hash": ih_hex
            })),
        ));
    }

    let (watch_cat_dir, _) = ensure_reflected_category_dirs(storage, &clean_category).await?;

    if payload.sequential || payload.file_priorities.is_some() {
        let mut hot = hydroxy_state::TorrentState::load_state(&ih_hex, &torrent_info)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": format!("Failed to initialize torrent state: {}", e) })),
                )
            })?;
        if payload.sequential {
            hot.sequential = 1;
        }
        if let Some(ref prios) = payload.file_priorities {
            let file_count = torrent_info.info.files.len().max(1);
            hot.file_priority = (0..file_count)
                .map(|i| {
                    prios
                        .get(i)
                        .copied()
                        .map(hydroxy_state::limit_file_priority)
                        .unwrap_or(hydroxy_state::FILE_PRIORITY_NORMAL)
                })
                .collect();
        }
        let _ = hydroxy_state::TorrentState::save_state(hot).await;
    }

    let raw_stem = payload
        .filename
        .trim()
        .strip_suffix(".torrent")
        .or_else(|| payload.filename.trim().strip_suffix(".TORRENT"))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&torrent_info.info.name);
    let safe_stem = hydroxy_utils::magnet::sanitize_filename_stem(raw_stem, &ih_hex);
    let dest_path = watch_cat_dir.join(format!("{}.torrent", safe_stem));
    let tmp_path = watch_cat_dir.join(format!(".{}.torrent.tmp", ih_hex));

    tokio::fs::write(&tmp_path, &raw_bytes).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Failed to write .torrent file: {}", e) })),
        )
    })?;
    tokio::fs::rename(&tmp_path, &dest_path).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Failed to finalize .torrent file: {}", e) })),
        )
    })?;

    let _ = ensure_storages_cached(&state).await;
    state
        .stats
        .upsert_storage_category(&storage.name, &clean_category);
    state.torrent_controls.trigger_watch_scan();
    for _ in 0..15 {
        if state.stats.snapshot_torrent(&ih_hex).is_some() {
            break;
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(20)).await;
    }

    Ok(Json(serde_json::json!({
        "status": "ok",
        "info_hash": ih_hex,
        "name": torrent_info.info.name,
        "storage": storage.name,
        "category": clean_category
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hydroxy_config::RemoteConfig;
    use std::net::Ipv4Addr;

    fn create_test_state() -> ServerState {
        let remote_config = RemoteConfig {
            rpc_enabled: true,
            web_ui_enabled: true,
            listen_address: std::net::IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            listen_port: 10000,
            username: "admin".to_string(),
            password: hydroxy_config::auth::hash_password("secret123"),
        };
        ServerState::new(
            Arc::new(StatsRegistry::new()),
            remote_config,
            Arc::new(TorrentControlRegistry::new()),
        )
    }

    #[test]
    fn test_unauthenticated_request() {
        let state = create_test_state();
        let req = Request::builder()
            .uri("/api/torrents")
            .body(axum::body::Body::empty())
            .unwrap();

        assert!(!is_authenticated(&state, &req));
    }

    #[test]
    fn test_bearer_token_authentication() {
        let state = create_test_state();
        let token = "valid_test_token_12345";
        state.add_session(token);

        let req = Request::builder()
            .uri("/api/torrents")
            .header("Authorization", format!("Bearer {}", token))
            .body(axum::body::Body::empty())
            .unwrap();

        assert!(is_authenticated(&state, &req));

        // Invalid token
        let req_invalid = Request::builder()
            .uri("/api/torrents")
            .header("Authorization", "Bearer invalid_token")
            .body(axum::body::Body::empty())
            .unwrap();

        assert!(!is_authenticated(&state, &req_invalid));
    }

    #[test]
    fn test_cookie_authentication() {
        let state = create_test_state();
        let token = "cookie_token_abc";
        state.add_session(token);

        let req = Request::builder()
            .uri("/api/torrents")
            .header(
                "Cookie",
                format!("other=123; hydroxy_session={}; test=1", token),
            )
            .body(axum::body::Body::empty())
            .unwrap();

        assert!(is_authenticated(&state, &req));
    }

    #[tokio::test]
    async fn test_max_active_sessions_cap_of_five() {
        let state = Arc::new(create_test_state());

        let mut tokens = Vec::new();
        for _ in 1..=6 {
            let payload = LoginPayload {
                username: "admin".into(),
                password: "secret123".into(),
            };
            let resp = login_handler(axum::extract::State(state.clone()), Json(payload))
                .await
                .expect("Login failed")
                .into_response();

            let set_cookie = resp
                .headers()
                .get(axum::http::header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap();
            assert!(set_cookie.contains("Max-Age=2592000"));

            let token = state
                .active_sessions
                .read()
                .unwrap()
                .back()
                .cloned()
                .unwrap();
            tokens.push(token);
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        // Only at most 5 sessions should be active
        assert_eq!(state.active_sessions.read().unwrap().len(), 5);

        // First session must be evicted
        let req_first = Request::builder()
            .uri("/api/torrents")
            .header("Authorization", format!("Bearer {}", tokens[0]))
            .body(axum::body::Body::empty())
            .unwrap();
        assert!(
            !is_authenticated(&state, &req_first),
            "First session should have been evicted"
        );

        // The remaining 5 sessions (tokens 1..=5) should be valid
        for (i, token) in tokens[1..].iter().enumerate() {
            let req = Request::builder()
                .uri("/api/torrents")
                .header("Authorization", format!("Bearer {}", token))
                .body(axum::body::Body::empty())
                .unwrap();
            assert!(
                is_authenticated(&state, &req),
                "Session {} should be active",
                i + 2
            );
        }
    }

    #[test]
    fn test_basic_auth_authentication() {
        let state = create_test_state();
        use base64::Engine;
        let creds_valid = base64::engine::general_purpose::STANDARD.encode("admin:secret123");
        let req = Request::builder()
            .uri("/api/torrents")
            .header("Authorization", format!("Basic {}", creds_valid))
            .body(axum::body::Body::empty())
            .unwrap();

        assert!(is_authenticated(&state, &req));

        let creds_wrong = base64::engine::general_purpose::STANDARD.encode("admin:wrongpass");
        let req_wrong = Request::builder()
            .uri("/api/torrents")
            .header("Authorization", format!("Basic {}", creds_wrong))
            .body(axum::body::Body::empty())
            .unwrap();

        assert!(!is_authenticated(&state, &req_wrong));
    }

    #[tokio::test]
    async fn test_endpoint_reports_server_and_auth_status() {
        let state = Arc::new(create_test_state());
        let token = "valid_ping_token";
        state.add_session(token);

        // Unauthenticated request -> 200 OK with authenticated: false
        let req_unauth = Request::builder()
            .uri("/api/test")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_unauth = test_endpoint(State(state.clone()), req_unauth)
            .await
            .into_response();
        assert_eq!(resp_unauth.status(), StatusCode::OK);
        let body_bytes = axum::body::to_bytes(resp_unauth.into_body(), usize::MAX)
            .await
            .unwrap();
        let json_unauth: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(json_unauth["status"], "ok");
        assert_eq!(json_unauth["authenticated"], false);
        assert!(json_unauth.get("token").is_none());

        // Invalid token -> 200 OK with authenticated: false
        let req_bad = Request::builder()
            .uri("/api/test")
            .header("Authorization", "Bearer wrong_token")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_bad = test_endpoint(State(state.clone()), req_bad)
            .await
            .into_response();
        assert_eq!(resp_bad.status(), StatusCode::OK);
        let body_bytes = axum::body::to_bytes(resp_bad.into_body(), usize::MAX)
            .await
            .unwrap();
        let json_bad: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(json_bad["status"], "ok");
        assert_eq!(json_bad["authenticated"], false);

        // Valid Bearer token -> 200 OK with authenticated: true, username (never echoes token)
        let req_auth = Request::builder()
            .uri("/api/test")
            .header("Authorization", format!("Bearer {}", token))
            .body(axum::body::Body::empty())
            .unwrap();
        let resp_auth = test_endpoint(State(state.clone()), req_auth)
            .await
            .into_response();
        assert_eq!(resp_auth.status(), StatusCode::OK);
        let body_bytes = axum::body::to_bytes(resp_auth.into_body(), usize::MAX)
            .await
            .unwrap();
        let json_auth: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(json_auth["status"], "ok");
        assert_eq!(json_auth["authenticated"], true);
        assert_eq!(json_auth["username"], "admin");
        assert!(json_auth.get("token").is_none());
    }

    #[tokio::test]
    async fn test_remove_state_file() {
        let temp_dir = std::env::temp_dir().join(format!(
            "hydroxy_test_state_{}",
            std::time::SystemTime::now().elapsed().unwrap().as_nanos()
        ));
        tokio::fs::create_dir_all(&temp_dir).await.unwrap();

        let info_hash = "0123456789abcdef0123456789abcdef01234567";
        let state_file = temp_dir.join(format!("{}.hot_state", info_hash));
        tokio::fs::write(&state_file, b"test state data")
            .await
            .unwrap();
        assert!(state_file.exists());

        remove_state_file(&temp_dir, info_hash).await;
        assert!(!state_file.exists());

        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }

    #[tokio::test]
    async fn test_remove_dottorrent_from_dir_by_name() {
        let temp_dir = std::env::temp_dir().join(format!(
            "hydroxy_test_watch_{}",
            std::time::SystemTime::now().elapsed().unwrap().as_nanos()
        ));
        let sub_dir = temp_dir.join("anime").join("movies");
        tokio::fs::create_dir_all(&sub_dir).await.unwrap();

        let info_hash = "abcdef1234567890abcdef1234567890abcdef12";
        let matching_torrent = sub_dir.join(format!("{}.torrent", info_hash));
        let non_matching_torrent = sub_dir.join("other.torrent");

        tokio::fs::write(&matching_torrent, b"dummy content")
            .await
            .unwrap();
        tokio::fs::write(&non_matching_torrent, b"other content")
            .await
            .unwrap();

        assert!(matching_torrent.exists());
        assert!(non_matching_torrent.exists());

        remove_dottorrent_from_dir(&temp_dir, info_hash).await;

        assert!(!matching_torrent.exists());
        assert!(non_matching_torrent.exists());

        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }

    #[tokio::test]
    async fn test_remove_downloaded_content() {
        let temp_dir = std::env::temp_dir().join(format!(
            "hydroxy_test_dl_{}",
            std::time::SystemTime::now().elapsed().unwrap().as_nanos()
        ));
        let category_dir = temp_dir.join("category_a");
        let torrent_folder = category_dir.join("MyTorrentFolder");
        tokio::fs::create_dir_all(&torrent_folder).await.unwrap();

        let file1 = torrent_folder.join("file1.mp4");
        tokio::fs::write(&file1, b"video data").await.unwrap();
        assert!(file1.exists());

        // Call remove_downloaded_content
        remove_downloaded_content(
            &temp_dir,
            "category_a",
            "MyTorrentFolder",
            &[file1.to_string_lossy().to_string()],
        )
        .await;

        assert!(!torrent_folder.exists());
        assert!(!file1.exists());

        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }

    #[tokio::test]
    async fn test_remove_torrent_handler() {
        let state = Arc::new(create_test_state());
        let info_hash = "1122334455667788990011223344556677889900".to_string();

        state.stats.register_torrent(
            &info_hash,
            "TestTorrent",
            "default",
            "General",
            10,
            1024,
            10240,
            vec![],
            vec![],
        );

        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
        state.torrent_controls.register(&info_hash, cmd_tx);

        assert!(state.stats.snapshot_torrent(&info_hash).is_some());

        let response = remove_torrent(
            Path(info_hash.clone()),
            State(state.clone()),
            Some(Json(RemoveTorrentPayload {
                delete_files: false,
            })),
        )
        .await;

        assert!(response.is_ok());

        // Control command received
        let cmd = cmd_rx.try_recv().unwrap();
        assert_eq!(cmd, TorrentCommand::Remove);

        // Stats unregistered
        assert!(state.stats.snapshot_torrent(&info_hash).is_none());
    }

    #[tokio::test]
    async fn test_read_log_tail_bounded() {
        let temp_file = std::env::temp_dir().join(format!(
            "hydroxy_test_log_{}.log",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut content = String::new();
        for i in 1..=1000 {
            content.push_str(&format!("2026-10-27 INFO line number {}\n", i));
        }
        tokio::fs::write(&temp_file, content.as_bytes())
            .await
            .unwrap();

        // Read only last 4 KB and at most 50 lines
        let tail = read_log_tail(&temp_file, 4096, 50).await.unwrap();
        let lines: Vec<&str> = tail.lines().collect();
        assert_eq!(lines.len(), 50);
        assert!(lines.last().unwrap().ends_with("line number 1000"));
        assert!(lines.first().unwrap().ends_with("line number 951"));

        let _ = tokio::fs::remove_file(&temp_file).await;
    }

    #[test]
    fn test_sessions_file_path_location() {
        let expected_data_dir = HydroxyConfig::data_dir().unwrap();
        let expected_sessions_file = expected_data_dir.join("active_sessions.json");
        let path = ServerState::sessions_file_path().unwrap();
        assert_eq!(path, expected_sessions_file);
        assert_ne!(
            path,
            HydroxyConfig::state_dir()
                .unwrap()
                .join("active_sessions.json")
        );
    }

    fn create_isolated_storage_test_state(base_dir: &std::path::Path) -> Arc<ServerState> {
        let watch_dir = base_dir.join("watch");
        let dl_dir = base_dir.join("downloads");
        let tmp_dir = base_dir.join("temp");
        std::fs::create_dir_all(&watch_dir).unwrap();
        std::fs::create_dir_all(&dl_dir).unwrap();
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let mut state = create_test_state();
        state.config_override = Some(HydroxyConfig {
            network_config: hydroxy_config::NetworkConfig {
                listen_address: std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
                listen_port: 19999,
                dht_enabled: false,
                dht_port: 19999,
                dht_bootstrap_routers: vec![],
                lpd_enabled: false,
            },
            limitations: hydroxy_config::Limitations::default(),
            storage_config: vec![hydroxy_config::StorageConfig {
                name: "nvme".to_string(),
                watch_directory: watch_dir.to_string_lossy().to_string(),
                download_directory: dl_dir.to_string_lossy().to_string(),
                temp_directory: Some(tmp_dir.to_string_lossy().to_string()),
                reflection: true,
                watch_directory_max_depth: 3,
                max_active_downloads: None,
            }],
            remote_config: state.remote_config.clone(),
            newly_generated_credentials: None,
        });
        Arc::new(state)
    }

    #[tokio::test]
    async fn test_category_crud_nested_and_max_depth() {
        let base_dir = std::env::temp_dir().join(format!(
            "hydroxy_cat_crud_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = create_isolated_storage_test_state(&base_dir);

        // 1. Create nested category up to max_depth = 3 -> creates reflected folders in watch, download, and temp
        let res = create_category_handler(
            State(state.clone()),
            Json(CreateCategoryPayload {
                storage: "nvme".into(),
                category: "Movies/Sci-Fi/2026".into(),
            }),
        )
        .await
        .expect("Expected nested category creation to succeed");
        assert_eq!(res.0["category"], "Movies/Sci-Fi/2026");
        assert!(base_dir.join("watch/Movies/Sci-Fi/2026").is_dir());
        assert!(base_dir.join("downloads/Movies/Sci-Fi/2026").is_dir());
        assert!(base_dir.join("temp/Movies/Sci-Fi/2026").is_dir());

        // 2. Exceeding max_depth (4 > 3) or path traversal ("../escape") must fail with 400 Bad Request
        let too_deep = create_category_handler(
            State(state.clone()),
            Json(CreateCategoryPayload {
                storage: "nvme".into(),
                category: "Movies/Sci-Fi/2026/Extra".into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(too_deep.0, StatusCode::BAD_REQUEST);

        let traversal = create_category_handler(
            State(state.clone()),
            Json(CreateCategoryPayload {
                storage: "nvme".into(),
                category: "../escape".into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(traversal.0, StatusCode::BAD_REQUEST);

        // 3. Register an active torrent inside "Movies/Sci-Fi/2026" -> deleting without remove_torrents returns 409 Conflict
        let ih = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        state.stats.register_torrent(
            ih,
            "Interstellar.mkv",
            "nvme",
            "Movies/Sci-Fi/2026",
            10,
            16_384,
            163_840,
            vec![],
            vec![],
        );
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
        state.torrent_controls.register(ih, cmd_tx);

        let conflict = delete_category_handler(
            State(state.clone()),
            Json(DeleteCategoryPayload {
                storage: "nvme".into(),
                category: "Movies/Sci-Fi".into(),
                remove_torrents: false,
                delete_files: false,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(conflict.0, StatusCode::CONFLICT);
        assert_eq!(conflict.1["active_torrents"], 1);

        // 4. Deleting parent category "Movies/Sci-Fi" with remove_torrents=true & delete_files=true removes child torrents & dirs
        let deleted = delete_category_handler(
            State(state.clone()),
            Json(DeleteCategoryPayload {
                storage: "nvme".into(),
                category: "Movies/Sci-Fi".into(),
                remove_torrents: true,
                delete_files: true,
            }),
        )
        .await
        .expect("Expected delete_category_handler to succeed");
        assert_eq!(deleted.0["removed_torrents"], 1);
        assert_eq!(cmd_rx.try_recv().unwrap(), TorrentCommand::Remove);
        assert!(state.stats.snapshot_torrent(ih).is_none());
        assert!(!base_dir.join("watch/Movies/Sci-Fi").exists());
        assert!(!base_dir.join("downloads/Movies/Sci-Fi").exists());

        let _ = tokio::fs::remove_dir_all(&base_dir).await;
    }

    #[tokio::test]
    async fn test_add_magnet_and_upload_torrent_handlers() {
        use base64::Engine;
        use hydroxy_bencode::decode::BencodedValue;
        use hydroxy_bencode::encode::encode;
        use hydroxy_utils::magnet::MagnetFileSpec;
        use std::collections::BTreeMap;

        let base_dir = std::env::temp_dir().join(format!(
            "hydroxy_magnet_upload_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = create_isolated_storage_test_state(&base_dir);

        // 1. Adding a magnet WITHOUT a category MUST be rejected (mandatory category rule)
        let missing_cat = add_magnet_handler(
            State(state.clone()),
            Json(AddMagnetPayload {
                magnet: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Ubuntu"
                    .into(),
                storage: "nvme".into(),
                category: "   ".into(),
                sequential: false,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_cat.0, StatusCode::BAD_REQUEST);

        // 2. Adding a valid magnet WITH a nested category stages `<watch>/<category>/<ih>.magnet` + reflected download dir
        let ih_hex = "0123456789abcdef0123456789abcdef01234567";
        let added = add_magnet_handler(
            State(state.clone()),
            Json(AddMagnetPayload {
                magnet: format!(
                    "magnet:?xt=urn:btih:{}&dn=Ubuntu+24.04&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce",
                    ih_hex
                ),
                storage: "nvme".into(),
                category: "Linux/ISOs".into(),
                sequential: true,
            }),
        )
        .await
        .expect("Expected add_magnet_handler to succeed");
        assert_eq!(added.0["category"], "Linux/ISOs");
        assert_eq!(added.0["added"][0], ih_hex);

        let stub_path = base_dir.join(format!("watch/Linux/ISOs/{}.magnet", ih_hex));
        assert!(stub_path.is_file());
        assert!(base_dir.join("downloads/Linux/ISOs").is_dir());

        let stub_content = tokio::fs::read_to_string(&stub_path).await.unwrap();
        let parsed_spec = MagnetFileSpec::parse(&stub_content).unwrap();
        assert!(parsed_spec.sequential);
        assert_eq!(
            parsed_spec.magnet.display_name.as_deref(),
            Some("Ubuntu 24.04")
        );

        // 3. Uploading a .torrent WITHOUT category fails; WITH category writes `<watch>/<category>/<stem>.torrent`
        let mut info_map = BTreeMap::new();
        info_map.insert(b"length".to_vec(), BencodedValue::Integer(16_384));
        info_map.insert(
            b"name".to_vec(),
            BencodedValue::String(b"archlinux.iso".to_vec()),
        );
        info_map.insert(b"piece length".to_vec(), BencodedValue::Integer(16_384));
        info_map.insert(b"pieces".to_vec(), BencodedValue::String(vec![0x42; 20]));
        let mut root_map = BTreeMap::new();
        root_map.insert(
            b"announce".to_vec(),
            BencodedValue::String(b"http://tracker.example.com/announce".to_vec()),
        );
        root_map.insert(b"info".to_vec(), BencodedValue::Dictionary(info_map));
        let raw_torrent = encode(&BencodedValue::Dictionary(root_map));
        let b64_torrent = base64::engine::general_purpose::STANDARD.encode(&raw_torrent);

        let missing_upload_cat = upload_torrent_handler(
            State(state.clone()),
            Json(UploadTorrentPayload {
                filename: "archlinux.torrent".into(),
                torrent_base64: b64_torrent.clone(),
                storage: "nvme".into(),
                category: "".into(),
                sequential: false,
                file_priorities: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_upload_cat.0, StatusCode::BAD_REQUEST);

        let uploaded = upload_torrent_handler(
            State(state.clone()),
            Json(UploadTorrentPayload {
                filename: "archlinux.torrent".into(),
                torrent_base64: b64_torrent,
                storage: "nvme".into(),
                category: "Linux/ISOs".into(),
                sequential: false,
                file_priorities: None,
            }),
        )
        .await
        .expect("Expected upload_torrent_handler to succeed");
        assert_eq!(uploaded.0["name"], "archlinux.iso");
        assert_eq!(uploaded.0["category"], "Linux/ISOs");
        assert!(
            base_dir
                .join("watch/Linux/ISOs/archlinux.torrent")
                .is_file()
        );

        let _ = tokio::fs::remove_dir_all(&base_dir).await;
    }

    #[tokio::test]
    async fn test_get_storages_serves_from_memory_until_manager_scan() {
        let base_dir = std::env::temp_dir().join(format!(
            "hydroxy_mem_storages_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = create_isolated_storage_test_state(&base_dir);

        // 1. Initial snapshot initializes cache with empty categories
        let _ = get_storages(State(state.clone())).await;
        let cached = state.stats.snapshot_storages().unwrap();
        assert_eq!(cached.len(), 1);
        assert!(cached[0].categories.is_empty());

        // 2. Creating a directory directly in the OS file manager MUST NOT trigger live disk scan on GET /api/storages
        tokio::fs::create_dir_all(base_dir.join("watch/manual_from_file_manager"))
            .await
            .unwrap();
        let _ = get_storages(State(state.clone())).await;
        assert!(
            state.stats.snapshot_storages().unwrap()[0]
                .categories
                .is_empty(),
            "GET /api/storages must read from StatsRegistry in memory, not rescan disk"
        );

        // 3. Creating a category via RPC updates StatsRegistry in memory immediately
        let _ = create_category_handler(
            State(state.clone()),
            Json(CreateCategoryPayload {
                storage: "nvme".into(),
                category: "Anime/2026".into(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            state.stats.snapshot_storages().unwrap()[0].categories,
            vec!["Anime".to_string(), "Anime/2026".to_string()]
        );

        let _ = tokio::fs::remove_dir_all(&base_dir).await;
    }
}
