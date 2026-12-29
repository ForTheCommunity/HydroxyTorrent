use std::{net::IpAddr, sync::Arc};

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
use tracing::info;

use crate::{
    control::TorrentControlRegistry,
    remote::api::{
        ServerState, add_magnet_handler, auth_middleware, auth_status_handler,
        create_category_handler, delete_category_handler, fetch_magnet_metadata_handler, get_logs,
        get_minor_logs, get_storages, get_system_stats, get_torrent_detail, get_torrents,
        login_handler, logout_handler, pause_torrent, reannounce_torrent, recheck_torrent,
        remove_torrent, resume_torrent, set_file_priorities_handler, set_sequential_download,
        set_torrent_limits_handler, shutdown_daemon, test_endpoint, unsubscribe_minor_logs,
        upload_torrent_handler,
    },
    stats::stats_registry::StatsRegistry,
};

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
            "/torrent/:info_hash",
            get(get_torrent_detail).delete(remove_torrent),
        )
        .route("/torrent/:info_hash/pause", post(pause_torrent))
        .route("/torrent/:info_hash/resume", post(resume_torrent))
        .route("/torrent/:info_hash/recheck", post(recheck_torrent))
        .route("/torrent/:info_hash/reannounce", post(reannounce_torrent))
        .route(
            "/torrent/:info_hash/sequential",
            post(set_sequential_download),
        )
        .route(
            "/torrent/:info_hash/limits",
            post(set_torrent_limits_handler),
        )
        .route(
            "/torrent/:info_hash/files/priority",
            post(set_file_priorities_handler),
        )
        .route(
            "/torrent/:info_hash/remove",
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

    if web_ui_enabled {
        let web_ui_path = if std::path::Path::new("target/hydroxy_rc_web_ui/index.html").exists() {
            std::path::PathBuf::from("target/hydroxy_rc_web_ui")
        } else if std::path::Path::new("hydroxy_controllers/hydroxy_rc/build/web/index.html")
            .exists()
        {
            std::path::PathBuf::from("hydroxy_controllers/hydroxy_rc/build/web")
        } else {
            let project_data_dir =
                HydroxyConfig::data_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            let p = project_data_dir.join("web_ui");
            if !p.exists() {
                let _ = fs::create_dir_all(&p).await;
            }
            p
        };

        let index_file = web_ui_path.join("index.html");
        if index_file.exists() {
            let root_service =
                ServeDir::new(&web_ui_path).not_found_service(ServeFile::new(&index_file));

            let fallback_service =
                ServeDir::new(&web_ui_path).not_found_service(ServeFile::new(&index_file));

            // serving web-ui at "/"
            app = app.route_service("/", root_service);
            // serves web-ui as a fallback for invalid path requests..
            app = app.fallback_service(fallback_service);
        }
    }

    let bind_address = format!("{}:{}", listen_address, listen_port);
    let listener = TcpListener::bind(&bind_address).await?;
    info!(target: "major", "Serving Web UI & RPC at http://{}/", bind_address);

    axum::serve(listener, app).await?;

    Ok(())
}
