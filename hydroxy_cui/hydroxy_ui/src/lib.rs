pub mod android_setup;
pub mod auth_view;
pub mod details;
pub mod dialogs;
pub mod mobile;
pub mod piece_map;
pub mod sidebar;
pub mod state;
pub mod style;
pub mod table;

use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use hydroxy_ui_core::PickedTorrentFile;
use hydroxy_ui_core::{
    BackendConnectionState, HydroxyBackend, IncomingTorrentLink, ThemeId, format_bytes,
    format_speed,
};
use rune::{
    Align, App, AppSpec, Cursor, Cx, Drag, El, Key, KeyEvent, Phase, Shadow, Side, Tx, col, el,
    icon, row, text, text_input,
};

use crate::android_setup::android_setup_view;
use crate::auth_view::rc_auth_view;
use crate::details::details_panel_view;
use crate::dialogs::{modal_overlay_view, open_about_modal};
use crate::mobile::mobile_view;
use crate::sidebar::sidebar_view;
use crate::state::{
    ActiveModal, AddSourceMode, AndroidStorageBridge, BulkTorrentAction, ContextMenuAnchor,
    ContextMenuKind, ContextMenuState, HydroxyUiState, WAKE_POLL, spawn_async,
};
use crate::style::{
    FONT_MD_SEMI, FONT_SM, FONT_SM_SEMI, FONT_XS, FONT_XS_BOLD, LOGOUT_ICON, POWER_ICON,
    SWITCH_ICON, c, c_alpha, logo_view, toolbar_button,
};
use crate::table::{context_menu_overlay, torrent_table_view};

pub const MOBILE_BREAKPOINT: f32 = 720.0;

pub fn build_app_spec(title: impl Into<std::borrow::Cow<'static, str>>) -> AppSpec<HydroxyUiState> {
    let mut spec = AppSpec::without_init(title, (1240.0, 760.0), view);
    spec.min_size = Some((360.0, 480.0));
    spec.poll = Some(poll);
    spec.on_key = Some(on_key);
    spec.scenes = &[
        ("demo", |s: &mut HydroxyUiState| {
            s.seed_demo_data();
        }),
        ("demo-light", |s: &mut HydroxyUiState| {
            s.seed_demo_data();
            s.set_theme(ThemeId::Light);
        }),
        ("demo-dracula", |s: &mut HydroxyUiState| {
            s.seed_demo_data();
            s.set_theme(ThemeId::Dracula);
        }),
        ("demo-matrix", |s: &mut HydroxyUiState| {
            s.seed_demo_data();
            s.set_theme(ThemeId::Matrix);
        }),
        ("demo-add-modal", |s: &mut HydroxyUiState| {
            s.seed_demo_data();
            s.open_add_torrent_modal(
                AddSourceMode::Magnet,
                Some("magnet:?xt=urn:btih:a1b2c3d4e5f60718293a4b5c6d7e8f9012345678&dn=debian-13.2.0-amd64-netinst.iso&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce&tr=https%3A%2F%2Ftorrent.debian.org%3A443%2Fannounce&tr=udp%3A%2F%2Fopen.stealth.si%3A80%2Fannounce".to_string()),
                None,
            );
        }),
        ("demo-delete-modal", |s: &mut HydroxyUiState| {
            s.seed_demo_data();
            let first = s.torrents.first().cloned().into_iter().collect::<Vec<_>>();
            s.open_delete_torrents_modal(&first);
        }),
        ("demo-delete-long-modal", |s: &mut HydroxyUiState| {
            s.seed_demo_data();
            if let Some(mut first) = s.torrents.first().cloned() {
                first.name = "Extremely.Long.Unbroken.Release.Name.With.No.Spaces.Whatsoever.2026.2160p.UHD.BluRay.REMUX.HEVC.DV.TrueHD.7.1.Atmos-HYDROXYTORRENT_VERIFICATION_LONG_FILENAME_CHECK.mkv".to_string();
                s.open_delete_torrents_modal(&[first]);
            }
        }),
        ("demo-power-menu", |s: &mut HydroxyUiState| {
            s.seed_demo_data();
            s.caps.supports_switch_account = true;
            s.caps.supports_logout = true;
            s.power_menu_open = true;
        }),
        ("demo-rc-login", |s: &mut HydroxyUiState| {
            s.headless_demo_mode = true;
            s.backend = None;
            let mut rc = crate::state::RcAuthState::new(false);
            rc.is_checking_session = false;
            rc.show_manual_form = true;
            s.rc_auth = Some(rc);
        }),
        ("demo-context-menu", |s: &mut HydroxyUiState| {
            s.seed_demo_data();
            let targets = s.torrents.first().cloned().into_iter().collect();
            s.context_menu = Some(ContextMenuState {
                anchor: ContextMenuAnchor::Point { x: 420.0, y: 120.0 },
                kind: ContextMenuKind::Torrent { targets },
            });
        }),
    ];
    spec
}

pub fn app_with_backend(backend: Arc<dyn HydroxyBackend>) -> App<HydroxyUiState> {
    app_with_backend_and_ready(backend, |_, _| {})
}

pub fn app_with_backend_and_ready(
    backend: Arc<dyn HydroxyBackend>,
    mut extra_on_ready: impl FnMut(&rune::AppHandle<HydroxyUiState>, &rune::WindowHandle) + 'static,
) -> App<HydroxyUiState> {
    let title = backend.meta().app_title.clone();
    let app = App::new(build_app_spec(title));
    let handle = app.handle();
    let init_handle = handle.clone();
    let ready_handle = handle.clone();
    app.init(move || {
        let mut s = HydroxyUiState::with_backend(backend);
        s.app_handle = Some(init_handle);
        s
    })
    .on_ready(move |win| {
        ready_handle.update(|s: &mut HydroxyUiState, tx: &mut Tx| {
            if !s.headless_demo_mode {
                s.trigger_poll_all(tx);
                s.drain_incoming_links(tx);
                tx.wake_at_key(WAKE_POLL, tx.clock() + 1.5);
            }
        });
        extra_on_ready(&ready_handle, win);
    })
    .on_open_url(handle_open_url)
}

pub fn app_for_rc(is_web: bool) -> App<HydroxyUiState> {
    app_for_rc_and_ready(is_web, |_, _| {})
}

pub fn app_for_rc_and_ready(
    is_web: bool,
    mut extra_on_ready: impl FnMut(&rune::AppHandle<HydroxyUiState>, &rune::WindowHandle) + 'static,
) -> App<HydroxyUiState> {
    let app = App::new(build_app_spec("Hydroxy RC"));
    let handle = app.handle();
    let init_handle = handle.clone();
    let ready_handle = handle.clone();
    app.init(move || {
        let mut s = HydroxyUiState::for_rc(is_web);
        s.app_handle = Some(init_handle);
        s
    })
    .on_ready(move |win| {
        ready_handle.update(|s: &mut HydroxyUiState, tx: &mut Tx| {
            if s.headless_demo_mode {
                return;
            }
            s.trigger_rc_startup();
            tx.wake_at_key(WAKE_POLL, tx.clock() + 1.5);
        });
        extra_on_ready(&ready_handle, win);
    })
    .on_open_url(handle_open_url)
}

pub fn app_for_android_setup(
    bridge: Arc<dyn AndroidStorageBridge>,
    warning: Option<String>,
) -> App<HydroxyUiState> {
    let app = App::new(build_app_spec("Hydroxide"));
    let handle = app.handle();
    let init_handle = handle.clone();
    app.init(move || {
        let mut s = HydroxyUiState::for_android_setup(bridge, warning);
        s.app_handle = Some(init_handle);
        s
    })
    .on_open_url(handle_open_url)
}

pub fn handle_open_url(s: &mut HydroxyUiState, url: &str, tx: &mut Tx) {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return;
    }
    if trimmed.to_ascii_lowercase().starts_with("magnet:") {
        s.enqueue_incoming_link(IncomingTorrentLink::Magnet(trimmed.to_string()), tx);
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path_str = trimmed.strip_prefix("file://").unwrap_or(trimmed);
        let path = std::path::Path::new(path_str);
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("torrent"))
            && let Ok(bytes) = std::fs::read(path)
        {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("added.torrent")
                .to_string();
            s.enqueue_incoming_link(
                IncomingTorrentLink::File(PickedTorrentFile { file_name, bytes }),
                tx,
            );
        }
    }
}

pub fn poll(s: &mut HydroxyUiState, clock: f64, tx: &mut Tx) -> bool {
    s.last_clock = clock;
    let mut dirty = false;

    // 1. Toast expiration
    if let Some(ref toast) = s.toast
        && clock >= toast.expires_at
    {
        s.toast = None;
        dirty = true;
    }

    // 2. Periodic live polling when backend is active (skip in headless demo)
    if s.backend.is_some() && !s.headless_demo_mode {
        if clock >= s.next_poll_at {
            s.next_poll_at = clock + 1.5;
            s.trigger_torrents_fetch(tx);
            s.trigger_stats_fetch(tx);
        }
        if clock >= s.next_storages_poll_at {
            s.next_storages_poll_at = clock + 4.0;
            s.trigger_storages_fetch(tx);
        }
        if (s.details_expanded || s.mobile_details_hash.is_some()) && clock >= s.next_detail_poll_at
        {
            s.next_detail_poll_at = clock + 2.0;
            s.trigger_detail_fetch(tx);
        }
        if matches!(s.modal, ActiveModal::LogViewer(_)) && clock >= s.next_log_poll_at {
            s.next_log_poll_at = clock + 1.2;
            s.trigger_log_fetch(tx);
        }
        tx.wake_at_key(WAKE_POLL, clock + 1.0);
    }

    dirty
}

pub fn on_key(s: &mut HydroxyUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // Modal Escape
    if !matches!(s.modal, ActiveModal::None) {
        if ev.key == Key::Escape {
            s.close_modal();
            return true;
        }
        return false;
    }

    // Mobile back from details or drawer
    if ev.key == Key::Escape {
        if s.context_menu.is_some() {
            s.context_menu = None;
            return true;
        }
        if s.power_menu_open {
            s.power_menu_open = false;
            return true;
        }
        if s.theme_menu_open {
            s.theme_menu_open = false;
            return true;
        }
        if s.mobile_drawer_open {
            s.mobile_drawer_open = false;
            return true;
        }
        if s.mobile_details_hash.is_some() {
            s.mobile_details_hash = None;
            return true;
        }
        if !s.selected_hashes.is_empty() {
            s.selected_hashes.clear();
            s.primary_hash = None;
            s.details_expanded = false;
            return true;
        }
        return false;
    }

    if s.backend.is_none() {
        return false;
    }

    match &ev.key {
        Key::Command('a') => {
            s.select_all_visible();
            true
        }
        Key::Command('o') => {
            s.open_add_torrent_modal(AddSourceMode::TorrentFile, None, None);
            true
        }
        Key::Command('l') => {
            s.open_log_viewer(tx);
            true
        }
        Key::Delete => {
            let targets = s.selected_torrents();
            if !targets.is_empty() {
                s.open_delete_torrents_modal(&targets);
                return true;
            }
            false
        }
        Key::Up | Key::Down => {
            let hashes: Vec<String> = s
                .visible_torrents()
                .into_iter()
                .map(|t| t.info_hash.clone())
                .collect();
            if hashes.is_empty() {
                return false;
            }
            let cur = s
                .primary_hash
                .as_deref()
                .and_then(|h| hashes.iter().position(|x| x == h));
            let next_idx = match (cur, &ev.key) {
                (None, _) => 0,
                (Some(i), Key::Up) => i.saturating_sub(1),
                (Some(i), Key::Down) => (i + 1).min(hashes.len() - 1),
                _ => 0,
            };
            let target = hashes[next_idx].clone();
            s.select_torrent(&target, false, ev.mods.shift, tx);
            true
        }
        Key::Text(ch) if ch == " " => {
            let targets = s.selected_torrents();
            if targets.is_empty() {
                return false;
            }
            let all_paused = targets.iter().all(|t| t.is_paused());
            let hashes: Vec<String> = targets.into_iter().map(|t| t.info_hash).collect();
            s.dispatch_bulk_action(
                if all_paused {
                    BulkTorrentAction::Resume
                } else {
                    BulkTorrentAction::Pause
                },
                hashes,
                tx,
            );
            true
        }
        _ => false,
    }
}

pub fn view(s: &HydroxyUiState, cx: &mut Cx<HydroxyUiState>) -> El {
    let safe = cx.safe_area();
    let kb = cx.keyboard_inset();
    let (win_w, _) = cx.window_size();

    let base = if let Some(ref setup) = s.android_setup {
        android_setup_view(s, setup, safe)
    } else if s.backend.is_none()
        && let Some(ref rc) = s.rc_auth
    {
        rc_auth_view(s, rc, safe)
    } else if win_w < MOBILE_BREAKPOINT {
        mobile_view(s, safe, kb)
    } else {
        desktop_view(s, safe)
    };

    let mut root = el()
        .key("hydroxy-root")
        .w_full()
        .h_full()
        .fill(c(s.theme.scaffold_bg))
        .accepts_extensions(&["torrent"])
        .on_drop_files(|s: &mut HydroxyUiState, paths, tx: &mut Tx| {
            #[cfg(not(target_arch = "wasm32"))]
            for path in paths {
                if let Ok(bytes) = std::fs::read(&path) {
                    let file_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("dropped.torrent")
                        .to_string();
                    s.enqueue_incoming_link(
                        IncomingTorrentLink::File(PickedTorrentFile { file_name, bytes }),
                        tx,
                    );
                }
            }
            #[cfg(target_arch = "wasm32")]
            let _ = (s, paths, tx);
        })
        .child(base);

    // Theme dropdown overlay
    if s.theme_menu_open {
        root = root.child(theme_menu_overlay(s));
    }

    // Power actions popup overlay (Switch / Logout / Shutdown)
    if s.power_menu_open {
        root = root.child(power_menu_overlay(s));
    }

    // In-window context menu overlay (Torrent actions & Column actions)
    if let Some(ctx_menu) = context_menu_overlay(s) {
        root = root.child(ctx_menu);
    }

    // Active modal dialog overlay
    if let Some(modal) = modal_overlay_view(s) {
        root = root.child(modal);
    }

    // Floating toast notification
    if let Some(ref toast) = s.toast {
        let t = &s.theme;
        root = root.child(
            el().key("hydroxy-toast")
                .pin(None, None, Some(16.0), Some(36.0))
                .px(14.0)
                .py(9.0)
                .radius(8.0)
                .fill(c(t.snackbar_bg))
                .border(
                    1.0,
                    c(if toast.is_error {
                        t.accent_red
                    } else {
                        t.popup_border
                    }),
                )
                .child(
                    text(toast.text.clone())
                        .font(FONT_SM_SEMI)
                        .color(c(if toast.is_error {
                            t.accent_red
                        } else {
                            t.snackbar_text
                        })),
                ),
        );
    }

    root
}

fn desktop_view(s: &HydroxyUiState, safe: [f32; 4]) -> El {
    let t = &s.theme;
    let [top, right, bottom, left] = safe;

    // Resizable sidebar divider
    let sidebar_resizer = el()
        .key("sidebar-resizer")
        .w(5.0)
        .h_full()
        .cursor(Cursor::ResizeColumn)
        .on_drag(|s: &mut HydroxyUiState, drag: &mut Drag, tx: &mut Tx| match drag.phase {
            Phase::Down => drag.data = s.sidebar_width,
            Phase::Move => {
                s.sidebar_width = (drag.data + drag.dx).clamp(140.0, 440.0);
                tx.instant();
            }
            Phase::Up => {
                if drag.cancelled() {
                    s.sidebar_width = drag.data;
                }
            }
        });

    let center_column = col()
        .key("center-column")
        .grow(1.0)
        .shrink()
        .h_full()
        .min_h(0.0)
        .child(torrent_table_view(s))
        .child(details_panel_view(s));

    col()
        .key("desktop-shell")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .fill(c(t.scaffold_bg))
        .child(desktop_top_bar(s))
        .child(
            row()
                .key("desktop-main-split")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sidebar_view(s))
                .child(sidebar_resizer)
                .child(center_column),
        )
        .child(desktop_status_bar(s))
}

fn desktop_top_bar(s: &HydroxyUiState) -> El {
    let t = &s.theme;

    let search_border = if s.has_regex_error {
        t.search_bar_error_border
    } else if !s.search_edit.text.is_empty() {
        t.search_bar_active_border
    } else {
        t.search_bar_border
    };

    let mut bar = row()
        .key("desktop-top-bar")
        .w_full()
        .h(44.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .fill(c(t.title_bar_bg))
        .border_sides([0.0, 0.0, 1.0, 0.0], c(t.title_bar_border))
        .child(logo_view(s.logo.as_ref(), 24.0, 6.0, t))
        .child(
            text(s.meta.app_title.clone())
                .font(FONT_MD_SEMI)
                .color(c(t.title_bar_text)),
        );

    if s.caps.supports_add_torrent || s.caps.supports_magnet {
        bar = bar.child(toolbar_button(
            "tb-add",
            "+ Add",
            t,
            Some(t.accent_green),
            |s: &mut HydroxyUiState, _| {
                s.open_add_torrent_modal(AddSourceMode::Magnet, None, None);
            },
        ));
    }

    // Flexible spacer + Search Box
    bar = bar
        .child(el().grow(1.0).h(1.0))
        .child(
            row()
                .key("search-box-wrap")
                .w(260.0)
                .h(28.0)
                .px(8.0)
                .gap(5.0)
                .items_center()
                .radius(6.0)
                .fill(c(t.search_bar_bg))
                .border(1.0, c(search_border))
                .child(text("⌕").font(FONT_SM).color(c(t.search_bar_icon)))
                .child(
                    text_input(&s.search_edit, FONT_SM)
                        .key("desktop-search-input")
                        .label("Search torrents")
                        .placeholder("Search torrents…", c(t.search_bar_hint))
                        .color(c(t.search_bar_text))
                        .single_line()
                        .align_y(rune::Align::Center)
                        .grow(1.0)
                        .h_full()
                        .clip_x()
                        .on_edit(|s: &mut HydroxyUiState| &mut s.search_edit)
                        .on_input_change(|s: &mut HydroxyUiState, _| s.validate_search()),
                )
                .child(
                    el().key("search-regex-btn")
                        .px(5.0)
                        .py(2.0)
                        .radius(4.0)
                        .fill(if s.is_regex {
                            c(t.search_bar_regex_active_bg)
                        } else {
                            c_alpha(t.search_bar_bg, 0.0)
                        })
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut HydroxyUiState| {
                            s.is_regex = !s.is_regex;
                            s.validate_search();
                        })
                        .child(
                            text(".*").font(FONT_XS_BOLD).color(c(if s.is_regex {
                                t.search_bar_regex_active_text
                            } else {
                                t.search_bar_regex_inactive_text
                            })),
                        ),
                ),
        )
        .child(toolbar_button(
            "tb-logs",
            "Logs",
            t,
            None,
            |s: &mut HydroxyUiState, tx: &mut Tx| s.open_log_viewer(tx),
        ))
        .child(toolbar_button(
            "tb-theme",
            format!("Theme: {}", s.theme_id.name()),
            t,
            None,
            |s: &mut HydroxyUiState, _| {
                s.power_menu_open = false;
                s.context_menu = None;
                s.theme_menu_open = !s.theme_menu_open;
            },
        ))
        .child(toolbar_button(
            "tb-about",
            "About",
            t,
            None,
            |s: &mut HydroxyUiState, _| open_about_modal(s),
        ));

    bar.child(
        el().key("tb-power")
            .size(30.0, 28.0)
            .center()
            .radius(5.0)
            .fill(if s.power_menu_open {
                c(t.popup_hover)
            } else {
                c(t.data_card_bg)
            })
            .hover_fill(c(t.popup_hover))
            .border(
                1.0,
                c(if s.power_menu_open {
                    t.accent_red
                } else {
                    t.divider
                }),
            )
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut HydroxyUiState| {
                s.theme_menu_open = false;
                s.context_menu = None;
                s.power_menu_open = !s.power_menu_open;
            })
            .child(icon(&POWER_ICON, 15.0).color(c(t.accent_red))),
    )
}

fn power_menu_overlay(s: &HydroxyUiState) -> El {
    let t = &s.theme;
    let mut menu = col()
        .key("power-dropdown")
        .w(188.0)
        .padding(8.0)
        .gap(6.0)
        .radius(8.0)
        .fill(c(t.popup_bg))
        .border(1.0, c(t.popup_border))
        .box_shadow(Shadow {
            x: 0.0,
            y: 6.0,
            blur: 18.0,
            spread: 0.0,
            color: rune::Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.42,
            },
            inset: false,
        })
        .anchored("tb-power", Side::Bottom, Align::End, 6.0);

    if s.caps.supports_switch_account {
        menu = menu.child(power_popup_button(
            "power-switch-acc",
            &SWITCH_ICON,
            "Switch Account",
            t.accent_blue,
            t,
            |s: &mut HydroxyUiState, _| {
                s.power_menu_open = false;
                if let (Some(backend), Some(handle)) = (s.backend.clone(), s.app_handle.clone()) {
                    spawn_async(async move {
                        backend.switch_account().await;
                        handle.update(|s: &mut HydroxyUiState, _| s.return_to_rc_auth(None));
                    });
                }
            },
        ));
    }

    if s.caps.supports_logout {
        menu = menu.child(power_popup_button(
            "power-logout",
            &LOGOUT_ICON,
            "Logout",
            t.accent_amber,
            t,
            |s: &mut HydroxyUiState, _| {
                s.power_menu_open = false;
                if let (Some(backend), Some(handle)) = (s.backend.clone(), s.app_handle.clone()) {
                    spawn_async(async move {
                        backend.logout().await;
                        handle.update(|s: &mut HydroxyUiState, _| {
                            s.return_to_rc_auth(Some("Signed out.".to_string()));
                        });
                    });
                }
            },
        ));
    }

    menu = menu.child(power_popup_button(
        "power-shutdown",
        &POWER_ICON,
        s.meta.shutdown_label.clone(),
        t.accent_red,
        t,
        |s: &mut HydroxyUiState, _| {
            s.power_menu_open = false;
            s.modal = ActiveModal::ShutdownConfirm;
        },
    ));

    el().key("power-menu-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press(|s: &mut HydroxyUiState| s.power_menu_open = false)
        .on_escape(|s: &mut HydroxyUiState, _tx: &mut Tx| s.power_menu_open = false)
        .child(menu)
}

fn power_popup_button(
    key: &str,
    ic: &'static rune::Icon,
    label: impl Into<String>,
    accent: hydroxy_ui_core::Rgba,
    t: &hydroxy_ui_core::HydroxyTheme,
    on_press: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .w_full()
        .h(34.0)
        .px(12.0)
        .gap(9.0)
        .items_center()
        .radius(6.0)
        .fill(c_alpha(accent, 0.12))
        .hover_fill(c_alpha(accent, 0.22))
        .border(1.0, c_alpha(accent, 0.35))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(icon(ic, 14.0).color(c(accent)))
        .child(text(label.into()).font(FONT_SM_SEMI).color(c(t.table_primary_text)))
}

fn theme_menu_overlay(s: &HydroxyUiState) -> El {
    let t = &s.theme;
    let mut menu = col()
        .key("theme-dropdown")
        .w(160.0)
        .padding(6.0)
        .gap(2.0)
        .radius(8.0)
        .fill(c(t.popup_bg))
        .border(1.0, c(t.popup_border))
        .box_shadow(Shadow {
            x: 0.0,
            y: 6.0,
            blur: 18.0,
            spread: 0.0,
            color: rune::Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.42,
            },
            inset: false,
        })
        .anchored("tb-theme", Side::Bottom, Align::End, 6.0);

    for theme_id in ThemeId::ALL {
        let active = s.theme_id == theme_id;
        menu = menu.child(
            row()
                .key(format!("theme-opt-{}", theme_id.code()))
                .w_full()
                .h(28.0)
                .px(10.0)
                .justify_between()
                .items_center()
                .radius(5.0)
                .fill(if active {
                    c(t.popup_hover)
                } else {
                    c_alpha(t.popup_bg, 0.0)
                })
                .hover_fill(c(t.popup_hover))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState| s.set_theme(theme_id))
                .child(
                    text(theme_id.name())
                        .font(if active { FONT_SM_SEMI } else { FONT_SM })
                        .color(c(if active {
                            t.accent_green
                        } else {
                            t.popup_text
                        })),
                )
                .child(
                    text(if active { "✓" } else { "" })
                        .font(FONT_XS_BOLD)
                        .color(c(t.accent_green)),
                ),
        );
    }

    el().key("theme-menu-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_press(|s: &mut HydroxyUiState| s.theme_menu_open = false)
        .on_escape(|s: &mut HydroxyUiState, _tx: &mut Tx| s.theme_menu_open = false)
        .child(menu)
}

fn desktop_status_bar(s: &HydroxyUiState) -> El {
    let t = &s.theme;
    let (down_spd, up_spd) = s.total_speeds();
    let (conn_label, conn_color) = match s.connection_state {
        BackendConnectionState::Connected => ("Connected", t.accent_green),
        BackendConnectionState::Connecting => ("Connecting…", t.accent_amber),
        BackendConnectionState::Disconnected => ("Disconnected", t.accent_red),
    };

    let dht_text = if s.system_stats.dht_enabled {
        format!(
            "DHT: {} nodes ({} good)",
            s.system_stats.dht_nodes, s.system_stats.dht_good_nodes
        )
    } else {
        "DHT: Off".to_string()
    };

    let mem_text = if s.system_stats.process_rss_bytes > 0 {
        format!(
            "{} RAM: {}",
            s.meta.process_memory_label,
            format_bytes(s.system_stats.process_rss_bytes)
        )
    } else {
        String::new()
    };

    row()
        .key("desktop-status-bar")
        .w_full()
        .h(26.0)
        .px(12.0)
        .gap(14.0)
        .items_center()
        .fill(c(t.status_bar_bg))
        .border_sides([1.0, 0.0, 0.0, 0.0], c(t.status_bar_border))
        .child(
            row()
                .gap(5.0)
                .items_center()
                .child(el().size(7.0, 7.0).radius(3.5).fill(c(conn_color)))
                .child(text(conn_label).font(FONT_XS_BOLD).color(c(conn_color))),
        )
        .child(
            text(dht_text)
                .font(FONT_XS)
                .color(c(t.status_bar_text)),
        )
        .child(
            text(mem_text)
                .font(FONT_XS)
                .color(c(t.memory_usage)),
        )
        .child(el().grow(1.0).h(1.0))
        .child(
            text(format!("{} torrents", s.torrents.len()))
                .font(FONT_XS)
                .color(c(t.status_bar_text)),
        )
        .child(
            text(format!("↓ {}", format_speed(down_spd)))
                .font(FONT_XS_BOLD)
                .color(c(t.download_speed)),
        )
        .child(
            text(format!("↑ {}", format_speed(up_spd)))
                .font(FONT_XS_BOLD)
                .color(c(t.upload_speed)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime};

    fn demo_runtime(size: (f32, f32)) -> Runtime<HydroxyUiState> {
        let mut s = HydroxyUiState::for_rc(false);
        s.seed_demo_data();
        s.backend = Some(Arc::new(hydroxy_ui_core::HttpDaemonBackend::new(None)));
        Runtime::new(s, view, size, Env::new(true, 1.0))
    }

    #[test]
    fn desktop_renders_sidebar_table_details_and_filters() {
        let mut rt = demo_runtime((1280.0, 760.0));
        rt.frame(0.0);

        assert!(rt.find("sidebar").is_some(), "sidebar should mount on desktop");
        assert!(rt.find("torrent-table-header").is_some(), "table header should mount");
        assert!(rt.find("details-panel").is_some(), "details panel should mount");
        assert!(rt.find("desktop-status-bar").is_some(), "status bar should mount");

        // Switch filter to Downloading via sidebar click
        let (dx, dy) = rt.find("sb-st-dl").expect("downloading filter present");
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.selected_filter,
            hydroxy_ui_core::TorrentFilter::Status("downloading".to_string())
        );
        assert_eq!(rt.state.visible_torrents().len(), 1);
    }

    #[test]
    fn mobile_layout_switches_below_breakpoint_and_opens_details() {
        let mut rt = demo_runtime((390.0, 844.0));
        rt.set_safe_area([32.0, 0.0, 24.0, 0.0]);
        rt.frame(0.0);

        assert!(rt.find("mobile-root").is_some(), "mobile shell should mount on narrow viewport");
        let first_key = format!("mob-card-{}", rt.state.torrents[0].info_hash);
        let (cx, cy) = rt.find(&first_key).expect("mobile torrent card present");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);

        assert!(rt.state.mobile_details_hash.is_some());
        assert!(rt.find("mob-details-root").is_some(), "mobile details view should open");

        // Escape (Android Back) closes details
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.mobile_details_hash.is_none());
    }

    #[test]
    fn add_modal_opens_and_closes_with_escape() {
        let mut rt = demo_runtime((1280.0, 760.0));
        rt.frame(0.0);

        let (ax, ay) = rt.find("tb-add").expect("add button present");
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        rt.frame(1.0 / 60.0);
        assert!(matches!(rt.state.modal, ActiveModal::AddTorrent(_)));
        assert!(rt.find("modal-add-torrent").is_some());

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(matches!(rt.state.modal, ActiveModal::None));
    }

    #[test]
    fn rc_startup_runs_both_core_and_extra_on_ready_hooks() {
        let extra_ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let extra_flag = Arc::clone(&extra_ran);
        let mut rt = app_for_rc_and_ready(false, move |_, _| {
            extra_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .headless_runtime_with_on_ready((960.0, 640.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            extra_ran.load(std::sync::atomic::Ordering::SeqCst),
            "caller on_ready hook must run without overwriting core RC startup"
        );
        // Without a saved token, login form mounts immediately instead of hanging on Connecting...
        if rt
            .state
            .rc_auth
            .as_ref()
            .is_some_and(|rc| !rc.accounts_store.active_account().is_some_and(|a| a.has_token()))
        {
            assert!(rt.find("rc-auth-card").is_some());
        }
    }

    #[test]
    fn torrent_context_menu_opens_on_row_left_click_and_triggers_recheck_modal() {
        let mut rt = demo_runtime((1280.0, 760.0));
        rt.frame(0.0);

        let ih = rt.state.torrents[0].info_hash.clone();
        assert!(
            rt.find(&format!("trow-menu-{ih}")).is_none(),
            "per-row ⋮ button should be removed"
        );

        // Plain left-click on the torrent row selects it and opens the context menu
        let row_key = format!("trow-{ih}");
        let (rx_row, ry_row) = rt.find(&row_key).expect("torrent row present");
        rt.pointer_down(rx_row, ry_row);
        rt.pointer_up(rx_row, ry_row);
        rt.frame(1.0 / 60.0);

        assert!(
            rt.find("torrent-context-menu").is_some(),
            "in-window torrent context menu should open on row left-click"
        );
        assert!(rt.find("ctx-pause").is_some());
        assert!(rt.find("ctx-reannounce").is_some());
        assert!(rt.find("ctx-recheck").is_some());
        assert!(rt.find("ctx-sequential").is_some());
        assert!(rt.find("ctx-limits").is_some());
        assert!(rt.find("ctx-remove").is_some());

        // Clicking Force Recheck opens the confirmation modal and closes the menu
        let (rx, ry) = rt.find("ctx-recheck").expect("recheck item present");
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(1.0 / 60.0);

        assert!(rt.state.context_menu.is_none());
        assert!(matches!(rt.state.modal, ActiveModal::RecheckConfirm(_)));
        assert!(rt.find("modal-recheck-confirm").is_some());
    }

    #[test]
    fn horizontal_scrollbar_renders_and_steps_right() {
        let mut rt = demo_runtime((1280.0, 760.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        assert!(
            rt.find("torrent-table-hbar").is_some(),
            "horizontal scrollbar should render when 16 columns exceed viewport width"
        );
        let (rx, ry) = rt
            .find("torrent-table-hbar-right")
            .expect("horizontal scrollbar right button present");
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.table_scroll_x > 0.0,
            "clicking horizontal scrollbar right button should scroll torrent rows horizontally"
        );
    }

    #[test]
    fn remove_modal_deletes_torrent_on_click() {
        let mut rt = demo_runtime((1280.0, 760.0));
        rt.frame(0.0);
        let initial_count = rt.state.torrents.len();
        let row_key = format!("trow-{}", rt.state.torrents[0].info_hash);
        let (mx, my) = rt.find(&row_key).expect("torrent row present");
        rt.pointer_down(mx, my);
        rt.pointer_up(mx, my);
        rt.frame(1.0 / 60.0);

        let (rx, ry) = rt.find("ctx-remove").expect("remove menu item present");
        rt.pointer_down(rx, ry);
        rt.pointer_up(rx, ry);
        rt.frame(1.0 / 60.0);

        assert!(matches!(rt.state.modal, ActiveModal::DeleteTorrents(_)));
        let (cx, cy) = rt.find("del-confirm").expect("Remove button present");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1.0 / 60.0);

        assert!(matches!(rt.state.modal, ActiveModal::None));
        assert_eq!(rt.state.torrents.len(), initial_count - 1);
    }

    #[test]
    fn power_menu_opens_and_shows_switch_logout_shutdown() {
        let mut rt = demo_runtime((1280.0, 760.0));
        rt.state.caps.supports_switch_account = true;
        rt.state.caps.supports_logout = true;
        rt.frame(0.0);

        assert!(rt.find("tb-switch-acc").is_none());
        assert!(rt.find("tb-logout").is_none());
        assert!(rt.find("tb-shutdown").is_none());

        let (px, py) = rt.find("tb-power").expect("power icon button present");
        rt.pointer_down(px, py);
        rt.pointer_up(px, py);
        rt.frame(1.0 / 60.0);

        assert!(rt.find("power-dropdown").is_some());
        assert!(rt.find("power-switch-acc").is_some());
        assert!(rt.find("power-logout").is_some());
        assert!(rt.find("power-shutdown").is_some());

        // Clicking Shutdown opens ShutdownConfirm modal and closes popup
        let (sx, sy) = rt.find("power-shutdown").expect("shutdown button present");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(1.0 / 60.0);

        assert!(!rt.state.power_menu_open);
        assert!(matches!(rt.state.modal, ActiveModal::ShutdownConfirm));
    }
}
