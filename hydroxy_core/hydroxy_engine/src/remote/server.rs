use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post},
};
use hydroxy_config::{HydroxyConfig, RemoteConfig};
use tokio::{fs, net::TcpListener};
use tower_http::{
    cors::CorsLayer,
    services::{ServeDir, ServeFile},
};
use tracing::{info, warn};

use crate::{
    control::TorrentControlRegistry,
    remote::api::{
        ServerState, add_magnet_handler, auth_middleware, auth_status_handler,
        create_category_handler, delete_category_handler, fetch_magnet_metadata_handler, get_logs,
        get_minor_logs, get_storages, get_system_stats, get_torrent_detail, get_torrents,
        login_handler, logout_handler, pause_torrent, reannounce_torrent, recheck_torrent,
        remove_torrent, resume_torrent, set_file_priorities_handler, set_sequential_download,
        set_super_seeding, set_torrent_limits_handler, shutdown_daemon, test_endpoint,
        unsubscribe_minor_logs, upload_torrent_handler,
    },
    stats::stats_registry::StatsRegistry,
};

pub(crate) fn build_router(server_state: Arc<ServerState>, web_ui_path: Option<&Path>) -> Router {
    // Public API routes (no auth required)
    let public_api = Router::new()
        .route("/test", get(test_endpoint))
        .route("/auth/login", post(login_handler));

    // Protected API routes (requires valid session token or Basic auth)
    let protected_api = Router::new()
        .route("/auth/logout", post(logout_handler))
        .route("/auth/status", get(auth_status_handler))
        .route("/torrents", get(get_torrents))
        .route("/torrents/magnet", post(add_magnet_handler))
        .route(
            "/torrents/magnet/metadata",
            post(fetch_magnet_metadata_handler),
        )
        .route(
            "/torrents/upload",
            post(upload_torrent_handler).layer(DefaultBodyLimit::max(48 * 1024 * 1024)),
        )
        .route("/storages", get(get_storages))
        .route(
            "/categories",
            post(create_category_handler).delete(delete_category_handler),
        )
        .route("/categories/delete", post(delete_category_handler))
        .route(
            "/torrent/{info_hash}",
            get(get_torrent_detail).delete(remove_torrent),
        )
        .route("/torrent/{info_hash}/pause", post(pause_torrent))
        .route("/torrent/{info_hash}/resume", post(resume_torrent))
        .route("/torrent/{info_hash}/recheck", post(recheck_torrent))
        .route("/torrent/{info_hash}/reannounce", post(reannounce_torrent))
        .route(
            "/torrent/{info_hash}/sequential",
            post(set_sequential_download),
        )
        .route(
            "/torrent/{info_hash}/super_seeding",
            post(set_super_seeding),
        )
        .route(
            "/torrent/{info_hash}/limits",
            post(set_torrent_limits_handler),
        )
        .route(
            "/torrent/{info_hash}/files/priority",
            post(set_file_priorities_handler),
        )
        .route(
            "/torrent/{info_hash}/remove",
            post(remove_torrent).delete(remove_torrent),
        )
        .route("/logs", get(get_logs))
        .route(
            "/logs/minor",
            get(get_minor_logs).delete(unsubscribe_minor_logs),
        )
        .route("/logs/minor/unsubscribe", post(unsubscribe_minor_logs))
        .route("/shutdown", post(shutdown_daemon).get(shutdown_daemon))
        .route("/system/stats", get(get_system_stats))
        .route_layer(axum::middleware::from_fn_with_state(
            server_state.clone(),
            auth_middleware,
        ));

    let api_routes = Router::new().merge(public_api).merge(protected_api);

    // tmp
    let cors = CorsLayer::very_permissive();

    // Base Router
    let mut app = Router::new()
        .nest("/api", api_routes)
        .layer(cors)
        .with_state(server_state);

    if let Some(web_ui_path) = web_ui_path {
        let index_file = web_ui_path.join("index.html");
        if index_file.exists() {
            let root_service =
                ServeDir::new(web_ui_path).not_found_service(ServeFile::new(&index_file));

            let fallback_service =
                ServeDir::new(web_ui_path).not_found_service(ServeFile::new(&index_file));

            // serving web-ui at "/"
            app = app.route_service("/", root_service);
            // serves web-ui as a fallback for invalid path requests..
            app = app.fallback_service(fallback_service);
        } else {
            warn!(
                target: "major",
                "Web UI is enabled, but '{}' was not found; static Web UI files will not be served.",
                index_file.display()
            );
        }
    }

    app
}

pub async fn start_server(
    listen_address: &IpAddr,
    listen_port: &u16,
    remote_config: RemoteConfig,
    stats_registry: Arc<StatsRegistry>,
    torrent_controls: Arc<TorrentControlRegistry>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let web_ui_enabled = remote_config.web_ui_enabled;
    let server_state = Arc::new(ServerState::new_with_persistence(
        stats_registry,
        remote_config,
        torrent_controls,
    ));

    let web_ui_path = if web_ui_enabled {
        let path = if Path::new("hydroxy_controllers/hydroxy_rc/build/web/index.html").exists() {
            PathBuf::from("hydroxy_controllers/hydroxy_rc/build/web")
        } else {
            let project_data_dir = HydroxyConfig::data_dir().unwrap_or_else(|_| PathBuf::from("."));
            let p = project_data_dir.join("web_ui");
            if !p.exists() {
                let _ = fs::create_dir_all(&p).await;
            }
            p
        };
        Some(path)
    } else {
        None
    };

    let app = build_router(server_state, web_ui_path.as_deref());

    let bind_address = format!("{}:{}", listen_address, listen_port);
    let listener = TcpListener::bind(&bind_address).await?;
    info!(target: "major", "Serving Web UI & RPC at http://{}/", bind_address);

    axum::serve(listener, app).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn test_server_state() -> Arc<ServerState> {
        let remote_config = RemoteConfig {
            rpc_enabled: true,
            web_ui_enabled: true,
            listen_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            listen_port: 0,
            username: "admin".to_string(),
            password: hydroxy_config::auth::hash_password("secret123"),
        };
        Arc::new(ServerState::new(
            Arc::new(StatsRegistry::new()),
            remote_config,
            Arc::new(TorrentControlRegistry::new()),
        ))
    }

    #[tokio::test]
    async fn test_router_serves_web_ui_and_api_routes() {
        let temp_dir = std::env::temp_dir().join(format!(
            "hydroxy_web_ui_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&temp_dir).await.unwrap();
        fs::write(
            temp_dir.join("index.html"),
            b"<html><body>WebUI</body></html>",
        )
        .await
        .unwrap();
        fs::write(temp_dir.join("app.js"), b"console.log('ok');")
            .await
            .unwrap();

        let state = test_server_state();
        let token = "test_session_token";
        state.add_session(token);
        let info_hash = "0123456789abcdef0123456789abcdef01234567";
        state.stats.register_torrent(
            info_hash,
            "SampleTorrent",
            "default",
            "General",
            1,
            16_384,
            16_384,
            vec![],
            vec![],
        );
        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::channel(4);
        state.torrent_controls.register(info_hash, cmd_tx);

        let app = build_router(state.clone(), Some(&temp_dir));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{}", addr);

        // 1. Root "/" serves index.html
        let root_resp = client.get(format!("{}/", base)).send().await.unwrap();
        assert_eq!(root_resp.status(), reqwest::StatusCode::OK);
        assert_eq!(
            root_resp.text().await.unwrap(),
            "<html><body>WebUI</body></html>"
        );

        // 2. Static asset inside web_ui dir is served
        let asset_resp = client.get(format!("{}/app.js", base)).send().await.unwrap();
        assert_eq!(asset_resp.status(), reqwest::StatusCode::OK);
        assert_eq!(asset_resp.text().await.unwrap(), "console.log('ok');");

        // 3. Unknown client-side route falls back to index.html (via not_found_service)
        let spa_resp = client
            .get(format!("{}/torrents/details", base))
            .send()
            .await
            .unwrap();
        assert_eq!(spa_resp.status(), reqwest::StatusCode::NOT_FOUND);
        assert_eq!(
            spa_resp.text().await.unwrap(),
            "<html><body>WebUI</body></html>"
        );

        // 4. Public API route works
        let api_test_resp = client
            .get(format!("{}/api/test", base))
            .send()
            .await
            .unwrap();
        assert_eq!(api_test_resp.status(), reqwest::StatusCode::OK);
        let api_json: serde_json::Value =
            serde_json::from_str(&api_test_resp.text().await.unwrap()).unwrap();
        assert_eq!(api_json["status"], "ok");

        // 5. Parameterized Axum 0.8 route `/api/torrent/{info_hash}` extracts `info_hash`
        let detail_resp = client
            .get(format!("{}/api/torrent/{}", base, info_hash))
            .header("Authorization", format!("Bearer {}", token))
            .send()
            .await
            .unwrap();
        assert_eq!(detail_resp.status(), reqwest::StatusCode::OK);
        let detail_json: serde_json::Value =
            serde_json::from_str(&detail_resp.text().await.unwrap()).unwrap();
        assert_eq!(detail_json["info_hash"], info_hash);
        assert_eq!(detail_json["name"], "SampleTorrent");
        assert_eq!(detail_json["super_seeding"], false);

        // 6. BEP 0016 route `/api/torrent/{info_hash}/super_seeding` toggles superseeding
        let super_resp = client
            .post(format!("{}/api/torrent/{}/super_seeding", base, info_hash))
            .header("Authorization", format!("Bearer {}", token))
            .header("Content-Type", "application/json")
            .body(r#"{"super_seeding":true}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(super_resp.status(), reqwest::StatusCode::OK);
        let super_json: serde_json::Value =
            serde_json::from_str(&super_resp.text().await.unwrap()).unwrap();
        assert_eq!(super_json["super_seeding"], true);
        assert_eq!(
            cmd_rx.try_recv().unwrap(),
            crate::control::TorrentCommand::SetSuperSeeding(true)
        );
        assert!(state.stats.snapshot_torrent(info_hash).unwrap().super_seeding);

        // 7. List and detail endpoints expose updated `super_seeding` field
        let list_resp = client
            .get(format!("{}/api/torrents", base))
            .header("Authorization", format!("Bearer {}", token))
            .send()
            .await
            .unwrap();
        assert_eq!(list_resp.status(), reqwest::StatusCode::OK);
        let list_json: serde_json::Value =
            serde_json::from_str(&list_resp.text().await.unwrap()).unwrap();
        assert_eq!(list_json[0]["super_seeding"], true);

        let detail_after_resp = client
            .get(format!("{}/api/torrent/{}", base, info_hash))
            .header("Authorization", format!("Bearer {}", token))
            .send()
            .await
            .unwrap();
        assert_eq!(detail_after_resp.status(), reqwest::StatusCode::OK);
        let detail_after_json: serde_json::Value =
            serde_json::from_str(&detail_after_resp.text().await.unwrap()).unwrap();
        assert_eq!(detail_after_json["super_seeding"], true);

        server_task.abort();
        let _ = fs::remove_dir_all(&temp_dir).await;
    }
}
