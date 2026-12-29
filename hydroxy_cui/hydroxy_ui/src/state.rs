use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::Arc;

use hydroxy_ui_core::{
    BackendCapabilities, BackendConnectionState, BackendMeta, ColumnKey, HttpDaemonBackend,
    HttpDaemonClient, HydroxyBackend, HydroxyTheme, IncomingTorrentLink, LogCategory, LogLevel,
    LogLine, ParsedTorrentPreview, PickedTorrentFile, SavedAccountsStore,
    ServerPingStatus, SessionStorage, SortState, StorageTarget, SystemStats, ThemeId,
    TorrentDetail, TorrentFilter, TorrentItem, TorrentLimits, UpdateCheckResult, filter_torrents,
    now_unix_secs, parse_torrent_preview, sort_torrents, validate_search_regex,
};
use rune::{AppHandle, Pixels, SecretInput, TextEdit, Tx, WakeKey};

use crate::style::load_app_logo;

#[cfg(not(target_arch = "wasm32"))]
static UI_TOKIO_RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
pub fn ui_tokio_handle() -> &'static tokio::runtime::Runtime {
    UI_TOKIO_RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("hydroxy-ui-async")
            .build()
            .expect("failed to build UI tokio runtime")
    })
}

/// Runs an async future off the UI thread (Tokio on native, `spawn_local` on wasm32).
#[cfg(not(target_arch = "wasm32"))]
pub fn spawn_async<F>(fut: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    ui_tokio_handle().spawn(fut);
}

#[cfg(target_arch = "wasm32")]
pub fn spawn_async<F>(fut: F)
where
    F: Future<Output = ()> + 'static,
{
    wasm_bindgen_futures::spawn_local(fut);
}

pub const WAKE_POLL: WakeKey = WakeKey::new(1);
pub const WAKE_TOAST: WakeKey = WakeKey::new(3);

#[derive(Debug, Clone, Default)]
pub struct AndroidStorageRootsInfo {
    pub internal_root: Option<String>,
    pub sd_card_root: Option<String>,
    pub sd_card_root_writable: bool,
    pub sd_card_app_root: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SafSelection {
    pub tree_uri: String,
    pub display_name: String,
}

/// Pluggable Android platform storage setup bridge (implemented via JNI in `hydroxide_rune`).
pub trait AndroidStorageBridge: Send + Sync {
    fn has_all_files_access(&self) -> bool;
    fn request_all_files_access(&self) -> bool;
    fn get_storage_roots(&self) -> AndroidStorageRootsInfo;
    fn pick_saf_tree(&self) -> Result<Option<SafSelection>, String>;
    fn launch_engine(
        &self,
        internal_root: String,
        external_root: Option<String>,
        saf_tree_uri: Option<String>,
    ) -> Result<Arc<dyn HydroxyBackend>, String>;
}

pub struct AndroidSetupState {
    pub bridge: Arc<dyn AndroidStorageBridge>,
    pub has_all_files_access: bool,
    pub roots: AndroidStorageRootsInfo,
    pub enable_direct_sd: bool,
    pub saf_selection: Option<SafSelection>,
    pub missing_root_warning: Option<String>,
    pub error_message: Option<String>,
    pub is_starting: bool,
}

impl AndroidSetupState {
    pub fn new(bridge: Arc<dyn AndroidStorageBridge>, warning: Option<String>) -> Self {
        let has_access = bridge.has_all_files_access();
        let roots = bridge.get_storage_roots();
        Self {
            bridge,
            has_all_files_access: has_access,
            roots,
            enable_direct_sd: true,
            saf_selection: None,
            missing_root_warning: warning,
            error_message: None,
            is_starting: false,
        }
    }
}

pub struct RcAuthState {
    pub client: HttpDaemonClient,
    pub is_web: bool,
    pub accounts_store: SavedAccountsStore,
    pub account_statuses: HashMap<String, ServerPingStatus>,
    pub show_manual_form: bool,
    pub label_edit: TextEdit,
    pub host_edit: TextEdit,
    pub username_edit: TextEdit,
    pub password_edit: SecretInput,
    pub is_checking_session: bool,
    pub is_submitting: bool,
    pub connecting_account_id: Option<String>,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
}

impl RcAuthState {
    pub fn new(is_web: bool) -> Self {
        let client = HttpDaemonClient::new(None);
        let accounts_store = if is_web {
            SavedAccountsStore::default()
        } else {
            SessionStorage::load_accounts()
        };
        let show_manual_form = is_web || accounts_store.accounts.is_empty();
        let initial_host = client.base_url();
        let needs_session_check =
            is_web || accounts_store.active_account().is_some_and(|a| a.has_token());
        Self {
            client,
            is_web,
            accounts_store,
            account_statuses: HashMap::new(),
            show_manual_form,
            label_edit: TextEdit::new(""),
            host_edit: TextEdit::new(initial_host),
            username_edit: TextEdit::new(""),
            password_edit: SecretInput::new(""),
            is_checking_session: needs_session_check,
            is_submitting: false,
            connecting_account_id: None,
            status_message: None,
            error_message: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddSourceMode {
    Magnet,
    TorrentFile,
}

pub struct AddTorrentModalState {
    pub mode: AddSourceMode,
    pub magnet_edit: TextEdit,
    pub picked_file: Option<PickedTorrentFile>,
    pub preview: Option<ParsedTorrentPreview>,
    pub file_priorities: Vec<u8>,
    pub expanded_dirs: HashSet<String>,
    pub storage: String,
    pub category: String,
    pub category_edit: TextEdit,
    pub sequential: bool,
    pub is_fetching_metadata: bool,
    pub is_submitting: bool,
    pub error: Option<String>,
}

pub struct LimitsModalState {
    pub hashes: Vec<String>,
    pub title: String,
    pub subtitle: String,
    pub dl_edit: TextEdit,
    pub ul_edit: TextEdit,
    pub peers_edit: TextEdit,
}

pub struct DeleteTorrentsModalState {
    pub hashes: Vec<String>,
    pub title: String,
    pub description: String,
    pub delete_files: bool,
    pub is_submitting: bool,
}

pub struct CreateCategoryModalState {
    pub storage: String,
    pub parent_category: Option<String>,
    pub max_depth: usize,
    pub name_edit: TextEdit,
    pub is_submitting: bool,
    pub error: Option<String>,
}

pub struct DeleteCategoryModalState {
    pub storage: String,
    pub category: String,
    pub torrent_count: usize,
    pub delete_files: bool,
    pub is_submitting: bool,
    pub error: Option<String>,
}

pub struct LogViewerModalState {
    pub category: LogCategory,
    pub sub_id: String,
    pub raw_major: String,
    pub major_lines: Vec<LogLine>,
    pub minor_lines: Vec<LogLine>,
    pub next_minor_num: usize,
    pub is_loading: bool,
    pub auto_scroll: bool,
    pub search_visible: bool,
    pub search_edit: TextEdit,
    pub level_filter: LogLevel,
}

pub struct AboutModalState {
    pub is_checking_updates: bool,
    pub update_result: Option<UpdateCheckResult>,
    pub update_error: Option<String>,
}

pub struct RecheckConfirmModalState {
    pub hashes: Vec<String>,
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub enum ContextMenuAnchor {
    Point { x: f32, y: f32 },
    ElementKey(String),
}

#[derive(Debug, Clone)]
pub enum ContextMenuKind {
    Torrent { targets: Vec<TorrentItem> },
    Column { col_idx: usize },
}

#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub anchor: ContextMenuAnchor,
    pub kind: ContextMenuKind,
}

pub enum ActiveModal {
    None,
    AddTorrent(AddTorrentModalState),
    TorrentLimits(LimitsModalState),
    DeleteTorrents(DeleteTorrentsModalState),
    RecheckConfirm(RecheckConfirmModalState),
    CreateCategory(CreateCategoryModalState),
    DeleteCategory(DeleteCategoryModalState),
    LogViewer(LogViewerModalState),
    About(AboutModalState),
    ShutdownConfirm,
}

pub struct ToastMessage {
    pub text: String,
    pub is_error: bool,
    pub expires_at: f64,
}

pub struct HydroxyUiState {
    pub backend: Option<Arc<dyn HydroxyBackend>>,
    pub rc_auth: Option<RcAuthState>,
    pub android_setup: Option<AndroidSetupState>,
    pub meta: BackendMeta,
    pub caps: BackendCapabilities,
    pub theme_id: ThemeId,
    pub theme: HydroxyTheme,
    pub logo: Option<Pixels>,
    pub app_handle: Option<AppHandle<HydroxyUiState>>,

    // Live data
    pub torrents: Vec<TorrentItem>,
    pub storages: Vec<StorageTarget>,
    pub system_stats: SystemStats,
    pub connection_state: BackendConnectionState,
    pub initial_loaded: bool,

    // Filter & Search
    pub selected_filter: TorrentFilter,
    pub search_edit: TextEdit,
    pub is_regex: bool,
    pub has_regex_error: bool,
    pub mobile_search_open: bool,

    // Table selection, sort, columns
    pub selected_hashes: HashSet<String>,
    pub primary_hash: Option<String>,
    pub anchor_hash: Option<String>,
    pub sort: SortState,
    pub column_order: Vec<ColumnKey>,
    pub column_widths: HashMap<ColumnKey, f32>,

    // Table scroll state (for visible draggable horizontal & vertical scrollbars)
    pub table_scroll_x: f32,
    pub table_scroll_x_max: f32,
    pub table_viewport_w: f32,
    pub table_scroll_y: f32,
    pub table_scroll_y_max: f32,
    pub table_viewport_h: f32,
    pub table_pointer_pos: Option<[f32; 2]>,

    // Sidebar & toolbar menus
    pub sidebar_width: f32,
    pub status_expanded: bool,
    pub storages_expanded: bool,
    pub collapsed_storages: HashSet<String>,
    pub expanded_categories: HashSet<String>,
    pub theme_menu_open: bool,
    pub power_menu_open: bool,

    // Bottom Details Panel
    pub details_expanded: bool,
    pub details_height: f32,
    pub active_tab: usize,
    pub active_detail: Option<TorrentDetail>,
    pub detail_hash: Option<String>,
    pub detail_loading: bool,
    pub detail_error: Option<String>,
    pub piece_map_hover_frac: Option<f32>,
    pub peers_sort: (usize, bool),
    pub trackers_sort: (usize, bool),
    pub expanded_file_dirs: HashSet<String>,

    // Mobile layout state
    pub mobile_drawer_open: bool,
    pub mobile_details_hash: Option<String>,

    // Modal & interactions
    pub modal: ActiveModal,
    pub context_menu: Option<ContextMenuState>,
    pub toast: Option<ToastMessage>,
    pub incoming_links: VecDeque<IncomingTorrentLink>,

    // Polling clocks & in-flight guards
    pub last_clock: f64,
    pub next_poll_at: f64,
    pub next_storages_poll_at: f64,
    pub next_detail_poll_at: f64,
    pub next_log_poll_at: f64,
    pub fetch_in_flight: bool,
    pub stats_in_flight: bool,
    pub storages_in_flight: bool,
    pub detail_in_flight: bool,
    pub log_in_flight: bool,
    pub headless_demo_mode: bool,
}

impl HydroxyUiState {
    pub fn with_backend(backend: Arc<dyn HydroxyBackend>) -> Self {
        let meta = backend.meta();
        let caps = backend.capabilities();
        let conn = backend.connection_state();
        let mut s = Self::base(meta, caps);
        s.backend = Some(backend);
        s.connection_state = conn;
        s
    }

    pub fn for_rc(is_web: bool) -> Self {
        let rc = RcAuthState::new(is_web);
        let temp = HttpDaemonBackend::from_client(rc.client.clone());
        let meta = temp.meta();
        let caps = temp.capabilities();
        let mut s = Self::base(meta, caps);
        s.rc_auth = Some(rc);
        s
    }

    pub fn for_android_setup(
        bridge: Arc<dyn AndroidStorageBridge>,
        warning: Option<String>,
    ) -> Self {
        let mut meta = BackendMeta::default();
        meta.app_title = "Hydroxide".to_string();
        meta.app_subtitle = "Standalone Client".to_string();
        meta.shutdown_label = "Quit".to_string();
        meta.shutdown_dialog_title = "Quit Hydroxide".to_string();
        meta.shutdown_dialog_message =
            "Are you sure you want to quit Hydroxide?\n\nAll active torrent transfers will save their progress and close cleanly.".to_string();
        let caps = BackendCapabilities {
            supports_logout: false,
            supports_switch_account: false,
            supports_add_torrent: true,
            supports_magnet: true,
            supports_category_management: true,
        };
        let mut s = Self::base(meta, caps);
        s.android_setup = Some(AndroidSetupState::new(bridge, warning));
        s
    }

    fn base(meta: BackendMeta, caps: BackendCapabilities) -> Self {
        let theme_id = SessionStorage::load_theme();
        let theme = theme_id.theme();
        let logo = load_app_logo(meta.use_remote_logo);
        let column_order = ColumnKey::ALL_DEFAULT.to_vec();
        let column_widths = ColumnKey::ALL_DEFAULT
            .iter()
            .map(|&k| (k, k.default_width()))
            .collect();

        Self {
            backend: None,
            rc_auth: None,
            android_setup: None,
            meta,
            caps,
            theme_id,
            theme,
            logo,
            app_handle: None,
            torrents: Vec::new(),
            storages: Vec::new(),
            system_stats: SystemStats::default(),
            connection_state: BackendConnectionState::Connecting,
            initial_loaded: false,
            selected_filter: TorrentFilter::All,
            search_edit: TextEdit::new(""),
            is_regex: false,
            has_regex_error: false,
            mobile_search_open: false,
            selected_hashes: HashSet::new(),
            primary_hash: None,
            anchor_hash: None,
            sort: SortState::default(),
            column_order,
            column_widths,
            table_scroll_x: 0.0,
            table_scroll_x_max: 0.0,
            table_viewport_w: 0.0,
            table_scroll_y: 0.0,
            table_scroll_y_max: 0.0,
            table_viewport_h: 0.0,
            table_pointer_pos: None,
            sidebar_width: 220.0,
            status_expanded: true,
            storages_expanded: true,
            collapsed_storages: HashSet::new(),
            expanded_categories: HashSet::new(),
            theme_menu_open: false,
            power_menu_open: false,
            details_expanded: false,
            details_height: 265.0,
            active_tab: 0,
            active_detail: None,
            detail_hash: None,
            detail_loading: false,
            detail_error: None,
            piece_map_hover_frac: None,
            peers_sort: (5, false),
            trackers_sort: (0, true),
            expanded_file_dirs: HashSet::new(),
            mobile_drawer_open: false,
            mobile_details_hash: None,
            modal: ActiveModal::None,
            context_menu: None,
            toast: None,
            incoming_links: VecDeque::new(),
            last_clock: 0.0,
            next_poll_at: 0.0,
            next_storages_poll_at: 0.0,
            next_detail_poll_at: 0.0,
            next_log_poll_at: 0.0,
            fetch_in_flight: false,
            stats_in_flight: false,
            storages_in_flight: false,
            detail_in_flight: false,
            log_in_flight: false,
            headless_demo_mode: false,
        }
    }

    pub fn set_theme(&mut self, id: ThemeId) {
        self.theme_id = id;
        self.theme = id.theme();
        self.theme_menu_open = false;
        self.power_menu_open = false;
        SessionStorage::save_theme(id);
    }

    pub fn show_toast(&mut self, text: impl Into<String>, is_error: bool, tx: &mut Tx) {
        let expires_at = tx.clock() + 3.2;
        self.toast = Some(ToastMessage {
            text: text.into(),
            is_error,
            expires_at,
        });
        tx.wake_at_key(WAKE_TOAST, expires_at);
    }

    pub fn validate_search(&mut self) {
        self.has_regex_error = !validate_search_regex(&self.search_edit.text, self.is_regex);
    }

    pub fn visible_torrents(&self) -> Vec<&TorrentItem> {
        let mut items = filter_torrents(
            &self.torrents,
            &self.selected_filter,
            &self.search_edit.text,
            self.is_regex,
        );
        sort_torrents(&mut items, self.sort);
        items
    }

    pub fn primary_torrent(&self) -> Option<&TorrentItem> {
        let ih = self.primary_hash.as_deref()?;
        self.torrents.iter().find(|t| t.info_hash == ih)
    }

    pub fn selected_torrents(&self) -> Vec<TorrentItem> {
        if self.selected_hashes.is_empty() {
            return self.primary_torrent().cloned().into_iter().collect();
        }
        self.torrents
            .iter()
            .filter(|t| self.selected_hashes.contains(&t.info_hash))
            .cloned()
            .collect()
    }

    pub fn total_speeds(&self) -> (f64, f64) {
        let mut down = 0.0;
        let mut up = 0.0;
        for t in &self.torrents {
            down += t.download_speed;
            up += t.upload_speed;
        }
        (down, up)
    }

    pub fn select_torrent(
        &mut self,
        info_hash: &str,
        toggle: bool,
        range: bool,
        tx: &mut Tx,
    ) {
        let visible_hashes: Vec<String> = self
            .visible_torrents()
            .into_iter()
            .map(|t| t.info_hash.clone())
            .collect();

        if toggle {
            if self.selected_hashes.contains(info_hash) {
                self.selected_hashes.remove(info_hash);
                if self.primary_hash.as_deref() == Some(info_hash) {
                    self.primary_hash = self.selected_hashes.iter().next().cloned();
                }
            } else {
                self.selected_hashes.insert(info_hash.to_string());
                self.primary_hash = Some(info_hash.to_string());
                self.details_expanded = true;
            }
            self.anchor_hash = Some(info_hash.to_string());
        } else if range
            && let Some(anchor) = self.anchor_hash.clone().or_else(|| self.primary_hash.clone())
        {
            if let (Some(a), Some(b)) = (
                visible_hashes.iter().position(|h| h == &anchor),
                visible_hashes.iter().position(|h| h == info_hash),
            ) {
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                self.selected_hashes.clear();
                for h in &visible_hashes[lo..=hi] {
                    self.selected_hashes.insert(h.clone());
                }
                self.primary_hash = Some(info_hash.to_string());
                self.details_expanded = true;
            }
        } else {
            self.selected_hashes.clear();
            self.selected_hashes.insert(info_hash.to_string());
            self.primary_hash = Some(info_hash.to_string());
            self.anchor_hash = Some(info_hash.to_string());
            self.details_expanded = true;
        }

        if self.detail_hash != self.primary_hash {
            self.active_detail = None;
            self.detail_hash = self.primary_hash.clone();
            self.detail_error = None;
            self.expanded_file_dirs.clear();
            self.trigger_detail_fetch(tx);
        }
    }

    pub fn select_all_visible(&mut self) {
        let hashes: Vec<String> = self
            .visible_torrents()
            .into_iter()
            .map(|t| t.info_hash.clone())
            .collect();
        self.selected_hashes = hashes.iter().cloned().collect();
        if self.primary_hash.is_none() {
            self.primary_hash = hashes.first().cloned();
        }
    }

    pub fn enqueue_incoming_link(&mut self, link: IncomingTorrentLink, tx: &mut Tx) {
        self.incoming_links.push_back(link);
        self.drain_incoming_links(tx);
    }

    pub fn drain_incoming_links(&mut self, _tx: &mut Tx) {
        if self.backend.is_none() || !matches!(self.modal, ActiveModal::None) {
            return;
        }
        let Some(next) = self.incoming_links.pop_front() else {
            return;
        };
        match next {
            IncomingTorrentLink::Magnet(uri) => {
                self.open_add_torrent_modal(AddSourceMode::Magnet, Some(uri), None);
            }
            IncomingTorrentLink::File(file) => {
                self.open_add_torrent_modal(AddSourceMode::TorrentFile, None, Some(file));
            }
        }
    }

    pub fn open_add_torrent_modal(
        &mut self,
        mode: AddSourceMode,
        magnet_uri: Option<String>,
        file: Option<PickedTorrentFile>,
    ) {
        let default_storage = match &self.selected_filter {
            TorrentFilter::Storage(st) | TorrentFilter::StorageCategory { storage: st, .. } => {
                st.clone()
            }
            _ => self
                .storages
                .first()
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "default".to_string()),
        };
        let default_category = match &self.selected_filter {
            TorrentFilter::StorageCategory { category, .. } if !category.is_empty() => {
                category.clone()
            }
            _ => "Uncategorized".to_string(),
        };

        let preview = file.as_ref().and_then(|f| parse_torrent_preview(&f.bytes));
        let file_priorities = preview
            .as_ref()
            .map(|p| vec![1u8; p.total_file_count.max(1)])
            .unwrap_or_default();

        self.modal = ActiveModal::AddTorrent(AddTorrentModalState {
            mode,
            magnet_edit: TextEdit::new(magnet_uri.unwrap_or_default()),
            picked_file: file,
            preview,
            file_priorities,
            expanded_dirs: HashSet::new(),
            storage: default_storage,
            category: default_category.clone(),
            category_edit: TextEdit::new(default_category),
            sequential: false,
            is_fetching_metadata: false,
            is_submitting: false,
            error: None,
        });
    }

    pub fn open_recheck_modal(&mut self, torrents: &[TorrentItem]) {
        if torrents.is_empty() {
            return;
        }
        let (title, description) = if torrents.len() == 1 {
            (
                "Force Recheck".to_string(),
                format!(
                    "Re-verify all downloaded pieces of \"{}\" against torrent hashes on disk? Active transfers for this torrent will pause while checking.",
                    torrents[0].name
                ),
            )
        } else {
            (
                format!("Force Recheck ({} Torrents)", torrents.len()),
                format!(
                    "Re-verify all downloaded pieces of {} selected torrents against their hashes on disk? Active transfers will pause while checking.",
                    torrents.len()
                ),
            )
        };
        self.modal = ActiveModal::RecheckConfirm(RecheckConfirmModalState {
            hashes: torrents.iter().map(|t| t.info_hash.clone()).collect(),
            title,
            description,
        });
    }

    pub fn open_limits_modal(&mut self, torrents: &[TorrentItem]) {
        if torrents.is_empty() {
            return;
        }
        let first = &torrents[0];
        let (title, subtitle, dl, ul, peers) = if torrents.len() == 1 {
            (
                "Torrent Limits".to_string(),
                first.name.clone(),
                first.max_download_speed_kbps,
                first.max_upload_speed_kbps,
                first.max_peers,
            )
        } else {
            let same_dl = torrents
                .iter()
                .all(|t| t.max_download_speed_kbps == first.max_download_speed_kbps);
            let same_ul = torrents
                .iter()
                .all(|t| t.max_upload_speed_kbps == first.max_upload_speed_kbps);
            let same_p = torrents.iter().all(|t| t.max_peers == first.max_peers);
            (
                format!("Torrent Limits ({} selected)", torrents.len()),
                format!("Applies to all {} selected torrents", torrents.len()),
                if same_dl {
                    first.max_download_speed_kbps
                } else {
                    0
                },
                if same_ul {
                    first.max_upload_speed_kbps
                } else {
                    0
                },
                if same_p { first.max_peers } else { 0 },
            )
        };
        self.modal = ActiveModal::TorrentLimits(LimitsModalState {
            hashes: torrents.iter().map(|t| t.info_hash.clone()).collect(),
            title,
            subtitle,
            dl_edit: TextEdit::new(dl.to_string()),
            ul_edit: TextEdit::new(ul.to_string()),
            peers_edit: TextEdit::new(peers.to_string()),
        });
    }

    pub fn open_delete_torrents_modal(&mut self, torrents: &[TorrentItem]) {
        if torrents.is_empty() {
            return;
        }
        let (title, description) = if torrents.len() == 1 {
            (
                "Remove Torrent".to_string(),
                format!(
                    "Remove \"{}\" from HydroxyTorrent? This stops transfers and removes saved state.",
                    torrents[0].name
                ),
            )
        } else {
            (
                format!("Remove {} Torrents", torrents.len()),
                format!(
                    "Remove {} selected torrents from HydroxyTorrent? This stops transfers and removes saved state.",
                    torrents.len()
                ),
            )
        };
        self.modal = ActiveModal::DeleteTorrents(DeleteTorrentsModalState {
            hashes: torrents.iter().map(|t| t.info_hash.clone()).collect(),
            title,
            description,
            delete_files: false,
            is_submitting: false,
        });
    }

    pub fn open_log_viewer(&mut self, tx: &mut Tx) {
        let sub_id = format!("rune_{}", now_unix_secs());
        self.modal = ActiveModal::LogViewer(LogViewerModalState {
            category: LogCategory::Major,
            sub_id,
            raw_major: String::new(),
            major_lines: Vec::new(),
            minor_lines: Vec::new(),
            next_minor_num: 1,
            is_loading: true,
            auto_scroll: true,
            search_visible: false,
            search_edit: TextEdit::new(""),
            level_filter: LogLevel::All,
        });
        self.trigger_log_fetch(tx);
    }

    pub fn close_modal(&mut self) {
        if let ActiveModal::LogViewer(ref lv) = self.modal
            && lv.category == LogCategory::Minor
            && let Some(backend) = self.backend.clone()
        {
            let sub_id = lv.sub_id.clone();
            spawn_async(async move {
                backend.unsubscribe_minor_logs(sub_id).await;
            });
        }
        self.modal = ActiveModal::None;
        self.context_menu = None;
        self.theme_menu_open = false;
        self.power_menu_open = false;
    }

    // -------------------------------------------------------------------------
    // Async Backend Dispatchers
    // -------------------------------------------------------------------------

    pub fn trigger_poll_all(&mut self, tx: &mut Tx) {
        if self.headless_demo_mode {
            return;
        }
        self.trigger_torrents_fetch(tx);
        self.trigger_stats_fetch(tx);
        self.trigger_storages_fetch(tx);
        self.trigger_detail_fetch(tx);
    }

    pub fn trigger_torrents_fetch(&mut self, _tx: &mut Tx) {
        if self.fetch_in_flight || self.headless_demo_mode {
            return;
        }
        let (Some(backend), Some(handle)) = (self.backend.clone(), self.app_handle.clone()) else {
            return;
        };
        if !backend.is_ready() {
            return;
        }
        self.fetch_in_flight = true;
        spawn_async(async move {
            let res = backend.get_torrents().await;
            let conn = backend.connection_state();
            handle.update(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                s.fetch_in_flight = false;
                s.connection_state = conn;
                if let Ok(list) = res {
                    s.torrents = list;
                    s.initial_loaded = true;
                }
            });
        });
    }

    pub fn trigger_stats_fetch(&mut self, _tx: &mut Tx) {
        if self.stats_in_flight || self.headless_demo_mode {
            return;
        }
        let (Some(backend), Some(handle)) = (self.backend.clone(), self.app_handle.clone()) else {
            return;
        };
        if !backend.is_ready() {
            return;
        }
        self.stats_in_flight = true;
        spawn_async(async move {
            let res = backend.get_system_stats().await;
            handle.update(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                s.stats_in_flight = false;
                if let Ok(stats) = res {
                    s.system_stats = stats;
                }
            });
        });
    }

    pub fn trigger_storages_fetch(&mut self, _tx: &mut Tx) {
        if self.storages_in_flight || self.headless_demo_mode {
            return;
        }
        let (Some(backend), Some(handle)) = (self.backend.clone(), self.app_handle.clone()) else {
            return;
        };
        if !backend.is_ready() {
            return;
        }
        self.storages_in_flight = true;
        spawn_async(async move {
            let res = backend.get_storages().await;
            handle.update(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                s.storages_in_flight = false;
                if let Ok(list) = res {
                    s.storages = list;
                }
            });
        });
    }

    pub fn trigger_detail_fetch(&mut self, _tx: &mut Tx) {
        if self.detail_in_flight || self.headless_demo_mode {
            return;
        }
        let target_hash = self
            .mobile_details_hash
            .clone()
            .or_else(|| self.details_expanded.then(|| self.primary_hash.clone()).flatten());
        let (Some(ih), Some(backend), Some(handle)) =
            (target_hash, self.backend.clone(), self.app_handle.clone())
        else {
            return;
        };
        if !backend.is_ready() {
            return;
        }
        self.detail_in_flight = true;
        if self.active_detail.as_ref().map(|d| d.info_hash.as_str()) != Some(ih.as_str()) {
            self.detail_loading = true;
        }
        spawn_async(async move {
            let res = backend.get_torrent_detail(ih.clone()).await;
            handle.update(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                s.detail_in_flight = false;
                s.detail_loading = false;
                let expected = s
                    .mobile_details_hash
                    .as_deref()
                    .or(s.primary_hash.as_deref());
                if expected != Some(ih.as_str()) {
                    return;
                }
                match res {
                    Ok(detail) => {
                        s.active_detail = Some(detail);
                        s.detail_error = None;
                    }
                    Err(err) => {
                        if s.active_detail.is_none() {
                            s.detail_error = Some(err);
                        }
                    }
                }
            });
        });
    }

    pub fn trigger_log_fetch(&mut self, _tx: &mut Tx) {
        if self.log_in_flight || self.headless_demo_mode {
            return;
        }
        let ActiveModal::LogViewer(ref lv) = self.modal else {
            return;
        };
        let (Some(backend), Some(handle)) = (self.backend.clone(), self.app_handle.clone()) else {
            return;
        };
        let cat = lv.category;
        let sub_id = lv.sub_id.clone();
        self.log_in_flight = true;
        spawn_async(async move {
            match cat {
                LogCategory::Major => {
                    let res = backend.get_major_logs().await;
                    handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        s.log_in_flight = false;
                        if let ActiveModal::LogViewer(ref mut lv) = s.modal
                            && lv.category == LogCategory::Major
                        {
                            lv.is_loading = false;
                            let raw = res.unwrap_or_else(|e| format!("Failed to fetch logs: {e}"));
                            let lines: Vec<&str> = raw.lines().collect();
                            let start = lines.len().saturating_sub(250);
                            lv.major_lines = lines[start..]
                                .iter()
                                .enumerate()
                                .filter(|(_, l)| !l.trim().is_empty())
                                .map(|(i, l)| LogLine::parse(i + 1, *l))
                                .collect();
                            lv.raw_major = raw;
                            if lv.auto_scroll {
                                tx.scroll_to_bottom("log-viewer-scroll");
                            }
                        }
                    });
                }
                LogCategory::Minor => {
                    let res = backend.get_minor_logs(sub_id).await;
                    handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        s.log_in_flight = false;
                        if let ActiveModal::LogViewer(ref mut lv) = s.modal
                            && lv.category == LogCategory::Minor
                        {
                            lv.is_loading = false;
                            if let Ok(incoming) = res
                                && !incoming.is_empty()
                            {
                                for entry in incoming {
                                    for sub in entry.lines() {
                                        if sub.trim().is_empty() {
                                            continue;
                                        }
                                        let num = lv.next_minor_num;
                                        lv.next_minor_num += 1;
                                        lv.minor_lines.push(LogLine::parse(num, sub));
                                    }
                                }
                                if lv.minor_lines.len() > 120 {
                                    let drop_n = lv.minor_lines.len() - 120;
                                    lv.minor_lines.drain(0..drop_n);
                                }
                                if lv.auto_scroll {
                                    tx.scroll_to_bottom("log-viewer-scroll");
                                }
                            }
                        }
                    });
                }
            }
        });
    }

    pub fn dispatch_bulk_action(&mut self, action: BulkTorrentAction, hashes: Vec<String>, tx: &mut Tx) {
        if hashes.is_empty() {
            return;
        }
        if self.headless_demo_mode {
            for t in &mut self.torrents {
                if hashes.contains(&t.info_hash) {
                    match action {
                        BulkTorrentAction::Pause => t.status = "paused".to_string(),
                        BulkTorrentAction::Resume => t.status = "downloading".to_string(),
                        BulkTorrentAction::SetSequential(v) => t.sequential = v,
                        BulkTorrentAction::Recheck => t.status = "checking".to_string(),
                        BulkTorrentAction::Reannounce => {}
                    }
                }
            }
            self.show_toast("Action applied", false, tx);
            return;
        }
        let (Some(backend), Some(handle)) = (self.backend.clone(), self.app_handle.clone()) else {
            return;
        };
        let label = match action {
            BulkTorrentAction::Pause => "Paused",
            BulkTorrentAction::Resume => "Resumed",
            BulkTorrentAction::Recheck => "Recheck queued for",
            BulkTorrentAction::Reannounce => "Reannounced",
            BulkTorrentAction::SetSequential(true) => "Enabled sequential download for",
            BulkTorrentAction::SetSequential(false) => "Disabled sequential download for",
        };
        let count = hashes.len();
        spawn_async(async move {
            for ih in hashes {
                match action {
                    BulkTorrentAction::Pause => {
                        let _ = backend.pause_torrent(ih).await;
                    }
                    BulkTorrentAction::Resume => {
                        let _ = backend.resume_torrent(ih).await;
                    }
                    BulkTorrentAction::Recheck => {
                        let _ = backend.recheck_torrent(ih).await;
                    }
                    BulkTorrentAction::Reannounce => {
                        let _ = backend.reannounce_torrent(ih).await;
                    }
                    BulkTorrentAction::SetSequential(seq) => {
                        let _ = backend.set_sequential(ih, seq).await;
                    }
                }
            }
            handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                s.show_toast(format!("{label} {count} torrent(s)"), false, tx);
                s.trigger_torrents_fetch(tx);
                s.trigger_detail_fetch(tx);
            });
        });
    }

    pub fn dispatch_set_limits(&mut self, hashes: Vec<String>, limits: TorrentLimits, tx: &mut Tx) {
        if self.headless_demo_mode {
            for t in &mut self.torrents {
                if hashes.contains(&t.info_hash) {
                    t.max_download_speed_kbps = limits.max_download_speed_kbps;
                    t.max_upload_speed_kbps = limits.max_upload_speed_kbps;
                    t.max_peers = limits.max_peers;
                }
            }
            self.modal = ActiveModal::None;
            self.show_toast("Torrent limits updated", false, tx);
            return;
        }
        let (Some(backend), Some(handle)) = (self.backend.clone(), self.app_handle.clone()) else {
            return;
        };
        self.modal = ActiveModal::None;
        spawn_async(async move {
            for ih in hashes {
                let _ = backend.set_torrent_limits(ih, limits).await;
            }
            handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                s.show_toast("Torrent limits saved", false, tx);
                s.trigger_torrents_fetch(tx);
                s.trigger_detail_fetch(tx);
            });
        });
    }

    pub fn dispatch_file_priority(
        &mut self,
        info_hash: String,
        file_ids: Vec<usize>,
        level: u8,
        tx: &mut Tx,
    ) {
        if file_ids.is_empty() {
            return;
        }
        if self.headless_demo_mode {
            if let Some(ref mut detail) = self.active_detail {
                let label = hydroxy_ui_core::torrent_parser::priority_label_for(level);
                for f in &mut detail.files {
                    if file_ids.contains(&f.id) {
                        f.priority = label.to_string();
                    }
                }
            }
            self.show_toast("File priority updated", false, tx);
            return;
        }
        let (Some(backend), Some(handle)) = (self.backend.clone(), self.app_handle.clone()) else {
            return;
        };
        let map: HashMap<usize, u8> = file_ids.into_iter().map(|id| (id, level)).collect();
        spawn_async(async move {
            let ok = backend.set_file_priorities(info_hash, map).await;
            handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                if ok {
                    s.show_toast("File priority updated", false, tx);
                    s.trigger_detail_fetch(tx);
                } else {
                    s.show_toast("Failed to update file priority", true, tx);
                }
            });
        });
    }

    pub fn confirm_delete_torrents(&mut self, tx: &mut Tx) {
        let ActiveModal::DeleteTorrents(ref mut dm) = self.modal else {
            return;
        };
        if dm.is_submitting {
            return;
        }
        let hashes = dm.hashes.clone();
        let delete_files = dm.delete_files;
        if self.headless_demo_mode {
            self.torrents.retain(|t| !hashes.contains(&t.info_hash));
            self.selected_hashes.retain(|h| !hashes.contains(h));
            if self
                .primary_hash
                .as_ref()
                .is_some_and(|h| hashes.contains(h))
            {
                self.primary_hash = None;
                self.active_detail = None;
            }
            self.modal = ActiveModal::None;
            self.show_toast(format!("Removed {} torrent(s)", hashes.len()), false, tx);
            return;
        }
        dm.is_submitting = true;
        let (Some(backend), Some(handle)) = (self.backend.clone(), self.app_handle.clone()) else {
            return;
        };
        spawn_async(async move {
            for ih in &hashes {
                let _ = backend.remove_torrent(ih.clone(), delete_files).await;
            }
            handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                s.selected_hashes.retain(|h| !hashes.contains(h));
                if s.primary_hash
                    .as_ref()
                    .is_some_and(|h| hashes.contains(h))
                {
                    s.primary_hash = None;
                    s.active_detail = None;
                }
                s.modal = ActiveModal::None;
                s.show_toast(format!("Removed {} torrent(s)", hashes.len()), false, tx);
                s.trigger_torrents_fetch(tx);
            });
        });
    }

    pub fn confirm_delete_category(&mut self, _tx: &mut Tx) {
        let ActiveModal::DeleteCategory(ref mut dc) = self.modal else {
            return;
        };
        if dc.is_submitting {
            return;
        }
        let storage = dc.storage.clone();
        let category = dc.category.clone();
        let delete_files = dc.delete_files;
        dc.is_submitting = true;
        let (Some(backend), Some(handle)) = (self.backend.clone(), self.app_handle.clone()) else {
            return;
        };
        spawn_async(async move {
            let res = backend
                .delete_category(storage.clone(), category.clone(), true, delete_files)
                .await;
            handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                match res {
                    Ok(()) => {
                        s.selected_filter = TorrentFilter::All;
                        s.modal = ActiveModal::None;
                        s.show_toast(format!("Deleted category '{category}'"), false, tx);
                        s.trigger_storages_fetch(tx);
                        s.trigger_torrents_fetch(tx);
                    }
                    Err(err) => {
                        if let ActiveModal::DeleteCategory(ref mut dc) = s.modal {
                            dc.is_submitting = false;
                            dc.error = Some(err);
                        }
                    }
                }
            });
        });
    }

    pub fn trigger_rc_startup(&mut self) {
        let Some(ref rc) = self.rc_auth else {
            return;
        };
        let Some(handle) = self.app_handle.clone() else {
            return;
        };
        let is_web = rc.is_web;
        let client = rc.client.clone();
        let store = rc.accounts_store.clone();
        spawn_async(async move {
            if is_web {
                let ping = client.test_connection().await;
                handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                    if ping.is_authenticated() {
                        let backend: Arc<dyn HydroxyBackend> =
                            Arc::new(HttpDaemonBackend::from_client(client));
                        s.activate_rc_backend(backend, tx);
                    } else if let Some(ref mut rc) = s.rc_auth {
                        rc.is_checking_session = false;
                        if ping.status == ServerPingStatus::Unreachable {
                            rc.error_message = ping.error;
                        }
                    }
                });
                return;
            }

            if let Some(active) = store.active_account().cloned()
                && active.has_token()
            {
                client.restore_session(
                    &active.server_host_url,
                    &active.auth_token,
                    &active.username,
                );
                let ping = client.test_connection().await;
                if ping.is_authenticated() {
                    handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        let backend: Arc<dyn HydroxyBackend> =
                            Arc::new(HttpDaemonBackend::from_client(client));
                        s.activate_rc_backend(backend, tx);
                    });
                    return;
                }
                let status = ping.status;
                let err = ping.error;
                let id = active.id.clone();
                let host = active.server_host_url.clone();
                let user = active.username.clone();
                let label = active.label.clone();
                let display = active.display_label();
                handle.update(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if let Some(ref mut rc) = s.rc_auth {
                        rc.is_checking_session = false;
                        rc.account_statuses.insert(id.clone(), status);
                        if status == ServerPingStatus::Unauthenticated {
                            rc.accounts_store.clear_token(&id, true);
                            SessionStorage::save_accounts(&rc.accounts_store);
                            rc.label_edit = TextEdit::new(label);
                            rc.host_edit = TextEdit::new(host);
                            rc.username_edit = TextEdit::new(user);
                            rc.show_manual_form = true;
                            rc.error_message = Some(format!(
                                "Session expired for {display}. Enter password to reconnect."
                            ));
                        } else {
                            rc.error_message = err;
                        }
                    }
                });
            } else {
                handle.update(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if let Some(ref mut rc) = s.rc_auth {
                        rc.is_checking_session = false;
                    }
                });
            }

            // Probe all saved accounts in background
            for acc in store.accounts {
                let res = HttpDaemonClient::ping_endpoint(
                    &acc.server_host_url,
                    acc.has_token().then_some(acc.auth_token.as_str()),
                )
                .await;
                let id = acc.id;
                handle.update(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if let Some(ref mut rc) = s.rc_auth {
                        rc.account_statuses.insert(id, res.status);
                    }
                });
            }
        });
    }

    pub fn activate_rc_backend(&mut self, backend: Arc<dyn HydroxyBackend>, tx: &mut Tx) {
        self.meta = backend.meta();
        self.caps = backend.capabilities();
        self.connection_state = backend.connection_state();
        self.backend = Some(backend);
        if let Some(ref mut rc) = self.rc_auth {
            rc.is_checking_session = false;
            rc.is_submitting = false;
            rc.connecting_account_id = None;
            rc.error_message = None;
        }
        self.trigger_poll_all(tx);
        self.drain_incoming_links(tx);
        tx.wake_at_key(WAKE_POLL, tx.clock() + 1.5);
    }

    pub fn return_to_rc_auth(&mut self, status_msg: Option<String>) {
        self.backend = None;
        self.torrents.clear();
        self.storages.clear();
        self.selected_hashes.clear();
        self.primary_hash = None;
        self.active_detail = None;
        self.modal = ActiveModal::None;
        self.context_menu = None;
        self.theme_menu_open = false;
        self.power_menu_open = false;
        if let Some(ref mut rc) = self.rc_auth {
            rc.accounts_store = if rc.is_web {
                SavedAccountsStore::default()
            } else {
                SessionStorage::load_accounts()
            };
            rc.is_checking_session = false;
            rc.is_submitting = false;
            rc.connecting_account_id = None;
            rc.status_message = status_msg;
            rc.error_message = None;
            rc.show_manual_form = rc.is_web || rc.accounts_store.accounts.is_empty();
        }
    }

    pub fn seed_demo_data(&mut self) {
        self.headless_demo_mode = true;
        self.connection_state = BackendConnectionState::Connected;
        if self.backend.is_none() {
            self.backend = Some(Arc::new(HttpDaemonBackend::new(None)));
        }
        self.initial_loaded = true;
        self.storages = vec![
            StorageTarget {
                name: "default".to_string(),
                watch_directory: "/downloads/dot_torrents".to_string(),
                download_directory: "/downloads".to_string(),
                temp_directory: None,
                max_depth: 3,
                categories: vec![
                    "Linux/ISOs".to_string(),
                    "Movies".to_string(),
                    "Music".to_string(),
                ],
            },
            StorageTarget {
                name: "external_ssd".to_string(),
                watch_directory: "/mnt/ssd/dot_torrents".to_string(),
                download_directory: "/mnt/ssd/downloads".to_string(),
                temp_directory: None,
                max_depth: 3,
                categories: vec!["Archives".to_string()],
            },
        ];
        self.torrents = vec![
            TorrentItem {
                info_hash: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_string(),
                name: "debian-13.2.0-amd64-netinst.iso".to_string(),
                storage: "default".to_string(),
                category: "Linux/ISOs".to_string(),
                size: 681_574_400,
                downloaded: 463_470_592,
                uploaded: 125_829_120,
                progress: 0.68,
                status: "downloading".to_string(),
                download_speed: 14_680_064.0,
                upload_speed: 2_097_152.0,
                peers: 42,
                total_pieces: 256,
                completed_pieces: 174,
                sequential: false,
                max_download_speed_kbps: 0,
                max_upload_speed_kbps: 0,
                max_peers: 0,
            },
            TorrentItem {
                info_hash: "b2c3d4e5f60718293a4b5c6d7e8f901234567890".to_string(),
                name: "Big.Buck.Bunny.4K.OpenMovie.2026".to_string(),
                storage: "default".to_string(),
                category: "Movies".to_string(),
                size: 4_294_967_296,
                downloaded: 4_294_967_296,
                uploaded: 8_589_934_592,
                progress: 1.0,
                status: "seeding".to_string(),
                download_speed: 0.0,
                upload_speed: 5_242_880.0,
                peers: 19,
                total_pieces: 1024,
                completed_pieces: 1024,
                sequential: true,
                max_download_speed_kbps: 0,
                max_upload_speed_kbps: 10240,
                max_peers: 80,
            },
            TorrentItem {
                info_hash: "c3d4e5f60718293a4b5c6d7e8f901234567890ab".to_string(),
                name: "archlinux-2026.12.01-x86_64.iso".to_string(),
                storage: "external_ssd".to_string(),
                category: "Archives".to_string(),
                size: 1_181_116_006,
                downloaded: 354_334_801,
                uploaded: 52_428_800,
                progress: 0.30,
                status: "paused".to_string(),
                download_speed: 0.0,
                upload_speed: 0.0,
                peers: 0,
                total_pieces: 512,
                completed_pieces: 154,
                sequential: false,
                max_download_speed_kbps: 5120,
                max_upload_speed_kbps: 1024,
                max_peers: 50,
            },
        ];
        self.system_stats = SystemStats {
            system_total_bytes: 16 * 1024 * 1024 * 1024,
            system_used_bytes: 6_800_000_000,
            process_rss_bytes: 42 * 1024 * 1024,
            dht_enabled: true,
            dht_port: 6881,
            dht_nodes: 248,
            dht_good_nodes: 182,
        };
        let first_ih = self.torrents[0].info_hash.clone();
        self.primary_hash = Some(first_ih.clone());
        self.selected_hashes.insert(first_ih.clone());
        self.details_expanded = true;
        self.expanded_categories
            .insert("default:Linux".to_string());
        // Synthesize realistic partial bitfield for piece map visualization
        let mut bitfield = vec![0u8; 32];
        for i in 0..256usize {
            if (i * 7 + 3) % 10 < 7 {
                bitfield[i / 8] |= 1 << (7 - (i % 8));
            }
        }
        use base64::Engine;
        let pieces_b64 = base64::engine::general_purpose::STANDARD.encode(&bitfield);
        self.active_detail = Some(TorrentDetail {
            info_hash: first_ih,
            name: self.torrents[0].name.clone(),
            storage: "default".to_string(),
            category: "Linux/ISOs".to_string(),
            size: self.torrents[0].size,
            downloaded: self.torrents[0].downloaded,
            uploaded: self.torrents[0].uploaded,
            progress: self.torrents[0].progress,
            status: "downloading".to_string(),
            download_speed: self.torrents[0].download_speed,
            upload_speed: self.torrents[0].upload_speed,
            peers: 42,
            total_pieces: 256,
            completed_pieces: 174,
            sequential: false,
            max_download_speed_kbps: 0,
            max_upload_speed_kbps: 0,
            max_peers: 0,
            pieces: pieces_b64,
            peer_list: vec![
                hydroxy_ui_core::PeerStats {
                    ip_addr: "198.51.100.24".to_string(),
                    port: 51413,
                    client_id: "Hydroxide/0.1.0".to_string(),
                    country_code: Some("DE".to_string()),
                    state: "Downloading".to_string(),
                    progress: 1.0,
                    downloaded_bytes: 142_000_000,
                    uploaded_bytes: 18_400_000,
                    download_speed: 6_420_000.0,
                    upload_speed: 420_000.0,
                    pieces_received: 54,
                    connected_duration_secs: 412,
                },
                hydroxy_ui_core::PeerStats {
                    ip_addr: "203.0.113.88".to_string(),
                    port: 6881,
                    client_id: "qBittorrent/5.0".to_string(),
                    country_code: Some("US".to_string()),
                    state: "Uploading".to_string(),
                    progress: 0.74,
                    downloaded_bytes: 88_000_000,
                    uploaded_bytes: 34_100_000,
                    download_speed: 4_150_000.0,
                    upload_speed: 1_120_000.0,
                    pieces_received: 31,
                    connected_duration_secs: 285,
                },
            ],
            trackers: vec![
                hydroxy_ui_core::TrackerStats {
                    tier: 0,
                    url: "[DHT]".to_string(),
                    status: "Working".to_string(),
                    peers: 28,
                    interval: 0,
                    next_announce: 0,
                },
                hydroxy_ui_core::TrackerStats {
                    tier: 1,
                    url: "https://bttracker.debian.org:6969/announce".to_string(),
                    status: "Working".to_string(),
                    peers: 14,
                    interval: 1800,
                    next_announce: now_unix_secs() + 940,
                },
            ],
            files: vec![
                hydroxy_ui_core::TorrentFileItem {
                    id: 0,
                    name: "debian-13.2.0-amd64-netinst.iso".to_string(),
                    path: "debian-13.2.0-amd64-netinst/debian-13.2.0-amd64-netinst.iso".to_string(),
                    size: 681_570_304,
                    progress: 0.68,
                    priority: "Normal".to_string(),
                },
                hydroxy_ui_core::TorrentFileItem {
                    id: 1,
                    name: "SHA256SUMS".to_string(),
                    path: "debian-13.2.0-amd64-netinst/SHA256SUMS".to_string(),
                    size: 4_096,
                    progress: 1.0,
                    priority: "High".to_string(),
                },
            ],
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkTorrentAction {
    Pause,
    Resume,
    Recheck,
    Reannounce,
    SetSequential(bool),
}
