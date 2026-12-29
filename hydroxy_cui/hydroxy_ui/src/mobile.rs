use hydroxy_ui_core::{TorrentItem, format_bytes, format_speed};
use rune::{Cursor, El, ScrollSpec, Tx, col, el, icon, row, text, text_input};

use crate::details::render_tab_content;
use crate::piece_map::piece_map_view;
use crate::sidebar::sidebar_view;
use crate::state::{
    AddSourceMode, BulkTorrentAction, ContextMenuAnchor, ContextMenuKind, ContextMenuState,
    HydroxyUiState,
};
use crate::style::{
    FONT_LG, FONT_MD_SEMI, FONT_SM, FONT_SM_SEMI, FONT_XS, FONT_XS_BOLD, POWER_ICON, c, c_alpha,
    logo_view, status_badge,
};

pub fn mobile_view(s: &HydroxyUiState, safe_area: [f32; 4], kb_inset: f32) -> El {
    let t = &s.theme;
    let [top, right, bottom, left] = safe_area;
    let bottom_pad = bottom.max(kb_inset);

    // Full-screen mobile details view when a torrent is opened
    if let Some(ref ih) = s.mobile_details_hash
        && let Some(tor) = s.torrents.iter().find(|x| &x.info_hash == ih)
    {
        return mobile_details_screen(s, tor, [top, right, bottom_pad, left]);
    }

    let visible = s.visible_torrents();
    let (down_spd, up_spd) = s.total_speeds();

    let mut cards = col().w_full().padding(10.0).gap(8.0);
    if visible.is_empty() {
        cards = cards.child(
            el().w_full().py(60.0).center().child(
                text("No torrents found")
                    .font(FONT_SM)
                    .color(c(t.table_secondary_text)),
            ),
        );
    } else {
        for tor in visible {
            cards = cards.child(mobile_torrent_card(s, tor));
        }
    }

    let mut root = col()
        .key("mobile-root")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom_pad)
        .pl(left)
        .fill(c(t.scaffold_bg))
        // Top App Bar
        .child(
            row()
                .w_full()
                .h(48.0)
                .px(10.0)
                .items_center()
                .gap(8.0)
                .fill(c(t.title_bar_bg))
                .border_sides([0.0, 0.0, 1.0, 0.0], c(t.title_bar_border))
                .child(
                    el().key("mob-menu-btn")
                        .size(34.0, 34.0)
                        .center()
                        .radius(6.0)
                        .hover_fill(c(t.popup_hover))
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut HydroxyUiState| {
                            s.mobile_drawer_open = !s.mobile_drawer_open;
                        })
                        .child(text("☰").font(FONT_LG).color(c(t.title_bar_icon))),
                )
                .child(logo_view(s.logo.as_ref(), 24.0, 6.0, t))
                .child(
                    text(s.meta.app_title.clone())
                        .font(FONT_MD_SEMI)
                        .color(c(t.title_bar_text))
                        .grow(1.0)
                        .truncate(),
                )
                .child(mob_icon_btn("mob-search-btn", "⌕", t, |s: &mut HydroxyUiState, _| {
                    s.mobile_search_open = !s.mobile_search_open;
                }))
                .child(mob_icon_btn("mob-add-btn", "+", t, |s: &mut HydroxyUiState, _| {
                    s.open_add_torrent_modal(AddSourceMode::Magnet, None, None);
                }))
                .child(mob_icon_btn("mob-logs-btn", "≡", t, |s: &mut HydroxyUiState, tx: &mut Tx| {
                    s.open_log_viewer(tx);
                }))
                .child(mob_icon_btn("mob-theme-btn", "◐", t, |s: &mut HydroxyUiState, _| {
                    s.set_theme(s.theme_id.next());
                }))
                .child(
                    el().key("tb-power")
                        .size(32.0, 32.0)
                        .center()
                        .radius(6.0)
                        .fill(c_alpha(t.data_card_bg, 0.6))
                        .hover_fill(c(t.popup_hover))
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut HydroxyUiState| {
                            s.theme_menu_open = false;
                            s.context_menu = None;
                            s.mobile_drawer_open = false;
                            s.power_menu_open = !s.power_menu_open;
                        })
                        .child(icon(&POWER_ICON, 15.0).color(c(t.accent_red))),
                ),
        );

    if s.mobile_search_open {
        root = root.child(
            row()
                .w_full()
                .px(10.0)
                .py(6.0)
                .gap(6.0)
                .items_center()
                .fill(c(t.title_bar_bg))
                .border_sides([0.0, 0.0, 1.0, 0.0], c(t.divider))
                .child(
                    text_input(&s.search_edit, FONT_SM)
                        .key("mob-search-input")
                        .label("Search torrents")
                        .placeholder("Search torrents…", c(t.search_bar_hint))
                        .color(c(t.search_bar_text))
                        .single_line()
                        .align_y(rune::Align::Center)
                        .grow(1.0)
                        .h(32.0)
                        .px(8.0)
                        .radius(6.0)
                        .clip_rounded(6.0)
                        .fill(c(t.search_bar_bg))
                        .border(1.0, c(t.search_bar_border))
                        .on_edit(|s: &mut HydroxyUiState| &mut s.search_edit)
                        .on_input_change(|s: &mut HydroxyUiState, _| s.validate_search()),
                )
                .child(mob_icon_btn("mob-regex-btn", ".*", t, |s: &mut HydroxyUiState, _| {
                    s.is_regex = !s.is_regex;
                    s.validate_search();
                })),
        );
    }

    root = root
        .child(
            col()
                .key("mob-torrent-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(cards),
        )
        // Compact Mobile Status Bar
        .child(
            row()
                .w_full()
                .h(30.0)
                .px(12.0)
                .justify_between()
                .items_center()
                .fill(c(t.status_bar_bg))
                .border_sides([1.0, 0.0, 0.0, 0.0], c(t.status_bar_border))
                .child(
                    text(format!("{} torrents", s.torrents.len()))
                        .font(FONT_XS)
                        .color(c(t.status_bar_text)),
                )
                .child(
                    row()
                        .gap(12.0)
                        .child(
                            text(format!("↓ {}", format_speed(down_spd)))
                                .font(FONT_XS_BOLD)
                                .color(c(t.download_speed)),
                        )
                        .child(
                            text(format!("↑ {}", format_speed(up_spd)))
                                .font(FONT_XS_BOLD)
                                .color(c(t.upload_speed)),
                        ),
                ),
        );

    // Slide-out drawer overlay
    if s.mobile_drawer_open {
        root = root.child(
            el().key("mob-drawer-backdrop")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(rune::Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.5,
                })
                .modal(true, |s: &mut HydroxyUiState| s.mobile_drawer_open = false)
                .on_escape(|s: &mut HydroxyUiState, _| s.mobile_drawer_open = false)
                .child(
                    el().w(260.0)
                        .h_full()
                        .pt(top)
                        .pb(bottom_pad)
                        .child(sidebar_view(s)),
                ),
        );
    }

    root
}

fn mobile_torrent_card(s: &HydroxyUiState, tor: &TorrentItem) -> El {
    let t = &s.theme;
    let ih_open = tor.info_hash.clone();
    let ih_toggle = tor.info_hash.clone();
    let paused = tor.is_paused();
    let tor_del = tor.clone();
    let tor_menu = tor.clone();
    let mob_menu_key = format!("mob-more-{}", tor.info_hash);
    let mob_menu_key_cb = mob_menu_key.clone();

    col()
        .key(format!("mob-card-{}", tor.info_hash))
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .radius(10.0)
        .fill(c(t.data_card_bg))
        .border(1.0, c(t.data_card_border))
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
            s.primary_hash = Some(ih_open.clone());
            s.mobile_details_hash = Some(ih_open.clone());
            s.active_tab = 0;
            s.trigger_detail_fetch(tx);
        })
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    text(tor.name.clone())
                        .font(FONT_SM_SEMI)
                        .color(c(t.table_primary_text))
                        .grow(1.0)
                        .truncate(),
                )
                .child(status_badge(&tor.status, t)),
        )
        .child(
            el().w_full()
                .h(6.0)
                .radius(3.0)
                .clip_rounded(3.0)
                .fill(c(t.table_progress_track))
                .child(
                    el().w_frac(tor.progress_clamped() as f32)
                        .h_full()
                        .fill(c(t.table_progress_fill)),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    text(format!(
                        "{} / {} ({})",
                        format_bytes(tor.effective_downloaded()),
                        format_bytes(tor.size),
                        tor.progress_percentage()
                    ))
                    .font(FONT_XS)
                    .color(c(t.table_secondary_text)),
                )
                .child(
                    text(format!(
                        "↓ {}  ↑ {}",
                        format_speed(tor.download_speed),
                        format_speed(tor.upload_speed)
                    ))
                    .font(FONT_XS_BOLD)
                    .color(c(t.download_speed)),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    text(format!("{} • {} peers • ETA {}", tor.storage_key(), tor.peers, tor.eta_string()))
                        .font(FONT_XS)
                        .color(c(t.table_secondary_text)),
                )
                .child(
                    row()
                        .gap(6.0)
                        .child(mob_action_pill(
                            &format!("mob-pr-{}", tor.info_hash),
                            if paused { "Resume" } else { "Pause" },
                            t.accent_green,
                            t,
                            move |s: &mut HydroxyUiState, tx: &mut Tx| {
                                let act = if paused {
                                    BulkTorrentAction::Resume
                                } else {
                                    BulkTorrentAction::Pause
                                };
                                s.dispatch_bulk_action(act, vec![ih_toggle.clone()], tx);
                            },
                        ))
                        .child(mob_action_pill(
                            &mob_menu_key,
                            "⋯",
                            t.accent_blue,
                            t,
                            move |s: &mut HydroxyUiState, _| {
                                s.context_menu = Some(ContextMenuState {
                                    anchor: ContextMenuAnchor::ElementKey(mob_menu_key_cb.clone()),
                                    kind: ContextMenuKind::Torrent {
                                        targets: vec![tor_menu.clone()],
                                    },
                                });
                            },
                        ))
                        .child(mob_action_pill(
                            &format!("mob-rm-{}", tor.info_hash),
                            "Remove",
                            t.accent_red,
                            t,
                            move |s: &mut HydroxyUiState, _| {
                                s.open_delete_torrents_modal(std::slice::from_ref(&tor_del));
                            },
                        )),
                ),
        )
}

fn mobile_details_screen(s: &HydroxyUiState, tor: &TorrentItem, pad: [f32; 4]) -> El {
    let t = &s.theme;
    let [top, right, bottom, left] = pad;
    let bitfield = s
        .active_detail
        .as_ref()
        .filter(|d| d.info_hash == tor.info_hash)
        .and_then(|d| d.decoded_bitfield());

    let tabs = [(0usize, "General"), (1, "Trackers"), (2, "Peers"), (4, "Files")];
    let mut tab_bar = row()
        .w_full()
        .h(36.0)
        .fill(c(t.tab_bar_bg))
        .border_sides([0.0, 0.0, 1.0, 0.0], c(t.divider));
    for (idx, label) in tabs {
        let active = s.active_tab == idx;
        tab_bar = tab_bar.child(
            row()
                .key(format!("mob-det-tab-{idx}"))
                .grow(1.0)
                .h_full()
                .center()
                .cursor(Cursor::Pointer)
                .border_sides(
                    [0.0, 0.0, if active { 2.0 } else { 0.0 }, 0.0],
                    c(t.tab_bar_active_indicator),
                )
                .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                    s.active_tab = idx;
                    s.trigger_detail_fetch(tx);
                })
                .child(
                    text(label)
                        .font(if active { FONT_XS_BOLD } else { FONT_XS })
                        .color(c(if active {
                            t.tab_bar_active_text
                        } else {
                            t.tab_bar_inactive_text
                        })),
                ),
        );
    }

    col()
        .key("mob-details-root")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .fill(c(t.scaffold_bg))
        .on_escape(|s: &mut HydroxyUiState, _tx: &mut Tx| {
            s.mobile_details_hash = None;
        })
        .child(
            row()
                .w_full()
                .h(48.0)
                .px(10.0)
                .items_center()
                .gap(8.0)
                .fill(c(t.title_bar_bg))
                .border_sides([0.0, 0.0, 1.0, 0.0], c(t.title_bar_border))
                .child(mob_icon_btn("mob-det-back", "←", t, |s: &mut HydroxyUiState, _| {
                    s.mobile_details_hash = None;
                }))
                .child(
                    text(tor.name.clone())
                        .font(FONT_MD_SEMI)
                        .color(c(t.title_bar_text))
                        .grow(1.0)
                        .truncate(),
                ),
        )
        .child(
            el().w_full()
                .px(12.0)
                .py(6.0)
                .fill(c(t.piece_map_bg))
                .child(piece_map_view(
                    "mob-det-piecemap",
                    tor.total_pieces,
                    tor.completed_pieces,
                    bitfield.as_deref(),
                    10.0,
                    false,
                    None,
                    t,
                )),
        )
        .child(tab_bar)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(10.0)
                .child(render_tab_content(s, tor, true)),
        )
}

fn mob_icon_btn(
    key: &str,
    glyph: &str,
    t: &hydroxy_ui_core::HydroxyTheme,
    on_press: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    el().key(key)
        .size(32.0, 32.0)
        .center()
        .radius(6.0)
        .fill(c_alpha(t.data_card_bg, 0.6))
        .hover_fill(c(t.popup_hover))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(text(glyph).font(FONT_MD_SEMI).color(c(t.title_bar_icon)))
}

fn mob_action_pill(
    key: &str,
    label: &str,
    color: hydroxy_ui_core::Rgba,
    _t: &hydroxy_ui_core::HydroxyTheme,
    on_press: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .h(24.0)
        .px(8.0)
        .center()
        .radius(5.0)
        .fill(c_alpha(color, 0.14))
        .border(1.0, c_alpha(color, 0.4))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(text(label).font(FONT_XS_BOLD).color(c(color)))
}
