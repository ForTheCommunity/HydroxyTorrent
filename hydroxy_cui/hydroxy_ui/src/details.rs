use hydroxy_ui_core::{
    FileTreeNode, HydroxyTheme, PeerStats, SelectionState, TorrentItem, TrackerStats,
    build_file_tree_from_items, format_bytes, format_duration, format_peer_limit, format_speed,
    format_speed_limit, now_unix_secs,
};
use rune::{Cursor, Drag, El, Phase, ScrollSpec, Tx, col, el, row, text};

use crate::piece_map::piece_map_view;
use crate::state::HydroxyUiState;
use crate::style::{
    FONT_MONO_SM, FONT_SM, FONT_SM_SEMI, FONT_XS, FONT_XS_BOLD, c, c_alpha, status_badge,
};

pub fn details_panel_view(s: &HydroxyUiState) -> El {
    let t = &s.theme;
    let selected = s.primary_torrent();

    let mut panel = col()
        .key("details-panel")
        .w_full()
        .fill(c(t.details_panel_bg))
        .border_sides([1.0, 0.0, 0.0, 0.0], c(t.details_panel_border));

    if s.details_expanded {
        panel = panel.h(s.details_height + 44.0);
        // Drag resize handle
        panel = panel.child(
            el().key("details-resize-handle")
                .w_full()
                .h(9.0)
                .center()
                .cursor(Cursor::ResizeRow)
                .on_drag(|s: &mut HydroxyUiState, drag: &mut Drag, tx: &mut Tx| {
                    match drag.phase {
                        Phase::Down => drag.data = s.details_height,
                        Phase::Move => {
                            s.details_height = (drag.data - drag.dy).clamp(110.0, 520.0);
                            tx.instant();
                        }
                        Phase::Up => {
                            if drag.cancelled() {
                                s.details_height = drag.data;
                            }
                        }
                    }
                })
                .child(
                    el().w(56.0)
                        .h(3.0)
                        .radius(1.5)
                        .fill(c(t.details_panel_resize_handle)),
                ),
        );
    }

    // Tab bar
    let tabs = [
        (0usize, "ℹ General"),
        (1, "◎ Trackers"),
        (2, "⊞ Peers"),
        (3, "⛁ HTTP Sources"),
        (4, "▤ Content"),
    ];

    let mut tab_row = row()
        .key("details-tab-bar")
        .w_full()
        .h(32.0)
        .items_center()
        .fill(c(t.tab_bar_bg))
        .border_sides([0.0, 0.0, 1.0, 0.0], c(t.divider));

    for (idx, label) in tabs {
        let active = s.details_expanded && s.active_tab == idx;
        tab_row = tab_row.child(
            row()
                .key(format!("details-tab-{idx}"))
                .h_full()
                .px(11.0)
                .items_center()
                .cursor(Cursor::Pointer)
                .fill(if active {
                    c(t.details_content_bg)
                } else {
                    c_alpha(t.tab_bar_bg, 0.0)
                })
                .hover_fill(c(t.popup_hover))
                .border_sides(
                    [0.0, 0.0, if active { 2.0 } else { 0.0 }, 0.0],
                    c(t.tab_bar_active_indicator),
                )
                .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                    if s.details_expanded && s.active_tab == idx {
                        s.details_expanded = false;
                    } else {
                        s.active_tab = idx;
                        s.details_expanded = true;
                        s.trigger_detail_fetch(tx);
                    }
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

    tab_row = tab_row
        .child(el().grow(1.0).h_full())
        .child(
            el().key("details-toggle-expand")
                .size(28.0, 28.0)
                .mr(6.0)
                .center()
                .radius(4.0)
                .hover_fill(c(t.popup_hover))
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut HydroxyUiState, tx: &mut Tx| {
                    s.details_expanded = !s.details_expanded;
                    if s.details_expanded {
                        s.trigger_detail_fetch(tx);
                    }
                })
                .child(
                    text(if s.details_expanded { "▾" } else { "▴" })
                        .font(FONT_SM)
                        .color(c(t.tab_bar_inactive_text)),
                ),
        );

    panel = panel.child(tab_row);

    if !s.details_expanded {
        return panel;
    }

    // Thin piece map strip across all tabs
    if let Some(tor) = selected {
        let bitfield = s
            .active_detail
            .as_ref()
            .filter(|d| d.info_hash == tor.info_hash)
            .and_then(|d| d.decoded_bitfield());
        panel = panel.child(
            el().w_full()
                .px(12.0)
                .py(4.0)
                .fill(c(t.piece_map_bg))
                .child(piece_map_view(
                    "details-strip-piecemap",
                    tor.total_pieces,
                    tor.completed_pieces,
                    bitfield.as_deref(),
                    8.0,
                    false,
                    None,
                    t,
                )),
        );
    }

    // Active tab content
    let content = match selected {
        None => el().w_full().grow(1.0).center().child(
            text("Select a torrent to view details")
                .font(FONT_SM)
                .color(c(t.details_empty_text)),
        ),
        Some(tor) => render_tab_content(s, tor, false),
    };

    panel.child(
        col()
            .key("details-content-body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .padding(12.0)
            .fill(c(t.details_content_bg))
            .child(content),
    )
}

pub fn render_tab_content(s: &HydroxyUiState, tor: &TorrentItem, compact: bool) -> El {
    match s.active_tab {
        0 => general_tab(s, tor),
        1 => trackers_tab(s, compact),
        2 => peers_tab(s, compact),
        3 => http_sources_tab(s, tor),
        4 => content_tab(s, tor),
        _ => general_tab(s, tor),
    }
}

fn general_tab(s: &HydroxyUiState, tor: &TorrentItem) -> El {
    let t = &s.theme;
    let bitfield = s
        .active_detail
        .as_ref()
        .filter(|d| d.info_hash == tor.info_hash)
        .and_then(|d| d.decoded_bitfield());
    let piece_len = if tor.total_pieces > 0 {
        tor.size / tor.total_pieces as u64
    } else {
        0
    };

    let pct = tor.progress_clamped() as f32;
    let progress_bar = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .child(
            text("Progress:")
                .font(FONT_SM)
                .color(c(t.data_label_text))
                .w(78.0),
        )
        .child(
            el().grow(1.0)
                .h(14.0)
                .radius(3.0)
                .clip_rounded(3.0)
                .fill(c(t.table_progress_track))
                .child(
                    el().w_frac(pct)
                        .h_full()
                        .fill(c(t.table_progress_fill)),
                ),
        )
        .child(
            text(tor.progress_percentage())
                .font(FONT_SM_SEMI)
                .color(c(t.table_primary_text)),
        );

    let piece_row = row()
        .w_full()
        .items_center()
        .gap(10.0)
        .child(
            text("Pieces Map:")
                .font(FONT_SM)
                .color(c(t.data_label_text))
                .w(78.0),
        )
        .child(
            el().grow(1.0).shrink().child(piece_map_view(
                "general-piecemap",
                tor.total_pieces,
                tor.completed_pieces,
                bitfield.as_deref(),
                16.0,
                true,
                s.piece_map_hover_frac,
                t,
            )),
        );

    let transfer_cards = row()
        .w_full()
        .gap(8.0)
        .child(metric_card(
            "Downloaded",
            &format_bytes(tor.effective_downloaded()),
            t.download_speed,
            t,
        ))
        .child(metric_card(
            "Uploaded",
            &format_bytes(tor.uploaded),
            t.upload_speed,
            t,
        ))
        .child(metric_card(
            "Down Speed",
            &format_speed(tor.download_speed),
            t.download_speed,
            t,
        ))
        .child(metric_card(
            "Up Speed",
            &format_speed(tor.upload_speed),
            t.upload_speed,
            t,
        ))
        .child(metric_card("Ratio", &tor.ratio_string(), t.accent_blue, t))
        .child(metric_card("ETA", &tor.eta_string(), t.accent_amber, t));

    let limits_cards = row()
        .w_full()
        .gap(8.0)
        .child(metric_card(
            "Down Limit",
            &format_speed_limit(tor.max_download_speed_kbps),
            t.table_primary_text,
            t,
        ))
        .child(metric_card(
            "Up Limit",
            &format_speed_limit(tor.max_upload_speed_kbps),
            t.table_primary_text,
            t,
        ))
        .child(metric_card(
            "Max Peers",
            &format_peer_limit(tor.max_peers),
            t.table_primary_text,
            t,
        ))
        .child(metric_card(
            "Sequential",
            if tor.sequential { "Enabled" } else { "Off" },
            if tor.sequential {
                t.accent_green
            } else {
                t.table_secondary_text
            },
            t,
        ));

    let info_grid = col()
        .w_full()
        .gap(4.0)
        .padding(10.0)
        .radius(6.0)
        .fill(c(t.data_card_bg))
        .border(1.0, c(t.data_card_border))
        .child(kv_line("Name", &tor.name, t, false))
        .child(kv_line("Info Hash", &tor.info_hash, t, true))
        .child(kv_line(
            "Storage / Category",
            &format!(
                "{} / {}",
                tor.storage_key(),
                if tor.category.is_empty() {
                    "Uncategorized"
                } else {
                    &tor.category
                }
            ),
            t,
            false,
        ))
        .child(kv_line(
            "Total Size / Pieces",
            &format!(
                "{}  •  {} / {} pieces ({} / piece)",
                format_bytes(tor.size),
                tor.completed_pieces,
                tor.total_pieces,
                format_bytes(piece_len)
            ),
            t,
            false,
        ));

    col()
        .key("tab-general-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(
            col()
                .w_full()
                .gap(7.0)
                .child(progress_bar)
                .child(piece_row)
                .child(
                    text("Transfer & Limits")
                        .font(FONT_SM_SEMI)
                        .color(c(t.table_primary_text)),
                )
                .child(transfer_cards)
                .child(limits_cards)
                .child(info_grid),
        )
}

fn trackers_tab(s: &HydroxyUiState, compact: bool) -> El {
    let t = &s.theme;
    let Some(detail) = s.active_detail.as_ref() else {
        return loading_or_error(s, "trackers");
    };

    let mut pinned: Vec<&TrackerStats> = detail
        .trackers
        .iter()
        .filter(|tr| tr.is_discovery())
        .collect();
    let mut others: Vec<&TrackerStats> = detail
        .trackers
        .iter()
        .filter(|tr| !tr.is_discovery())
        .collect();

    let (sort_col, asc) = s.trackers_sort;
    others.sort_by(|a, b| {
        let ord = match sort_col {
            0 => a.tier.cmp(&b.tier),
            1 => a.url.cmp(&b.url),
            2 => a.status.cmp(&b.status),
            3 => a.peers.cmp(&b.peers),
            4 => a.next_announce.cmp(&b.next_announce),
            _ => std::cmp::Ordering::Equal,
        };
        if asc { ord } else { ord.reverse() }
    });
    pinned.extend(others);

    if pinned.is_empty() {
        return el().w_full().grow(1.0).center().child(
            text("No trackers reported for this torrent.")
                .font(FONT_SM)
                .color(c(t.details_empty_text)),
        );
    }

    let now = now_unix_secs();
    let mut list = col().w_full().gap(if compact { 6.0 } else { 0.0 });

    if !compact {
        list = list.child(
            row()
                .w_full()
                .h(26.0)
                .px(8.0)
                .items_center()
                .fill(c(t.table_header_bg))
                .border_sides([0.0, 0.0, 1.0, 0.0], c(t.table_divider))
                .child(sortable_sub_header("Tier", 56.0, 0, s.trackers_sort, t, true))
                .child(sortable_sub_header("URL", 360.0, 1, s.trackers_sort, t, true))
                .child(sortable_sub_header("Status", 120.0, 2, s.trackers_sort, t, true))
                .child(sortable_sub_header("Peers", 70.0, 3, s.trackers_sort, t, true))
                .child(sortable_sub_header("Reannounce", 110.0, 4, s.trackers_sort, t, true)),
        );
    }

    for (i, tr) in pinned.iter().enumerate() {
        let reannounce = tr.reannounce_in_string(now);
        if compact {
            list = list.child(
                col()
                    .key(format!("tr-card-{i}"))
                    .w_full()
                    .padding(10.0)
                    .gap(4.0)
                    .radius(6.0)
                    .fill(c(t.data_card_bg))
                    .border(1.0, c(t.data_card_border))
                    .child(
                        text(tr.url.clone())
                            .font(FONT_SM_SEMI)
                            .color(c(t.table_primary_text))
                            .truncate(),
                    )
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .child(status_badge(&tr.status, t))
                            .child(
                                text(format!("Tier {} • {} peers • {}", tr.tier, tr.peers, reannounce))
                                    .font(FONT_XS)
                                    .color(c(t.table_secondary_text)),
                            ),
                    ),
            );
        } else {
            let bg = if i % 2 == 1 {
                t.table_row_alt_bg
            } else {
                t.table_row_bg
            };
            let copy_url = tr.url.clone();
            list = list.child(
                row()
                    .key(format!("tr-row-{i}"))
                    .w_full()
                    .h(28.0)
                    .px(8.0)
                    .items_center()
                    .fill(c(bg))
                    .hover_fill(c(t.table_row_hover))
                    .border_sides([0.0, 0.0, 1.0, 0.0], c(t.table_divider))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        tx.copy(copy_url.clone());
                        s.show_toast("Tracker URL copied", false, tx);
                    })
                    .child(
                        text(if tr.is_discovery() {
                            "—".to_string()
                        } else {
                            tr.tier.to_string()
                        })
                        .font(FONT_SM)
                        .color(c(t.table_secondary_text))
                        .w(56.0),
                    )
                    .child(
                        text(tr.url.clone())
                            .font(FONT_MONO_SM)
                            .color(c(t.table_primary_text))
                            .w(360.0)
                            .truncate(),
                    )
                    .child(el().w(120.0).child(status_badge(&tr.status, t)))
                    .child(
                        text(tr.peers.to_string())
                            .font(FONT_SM)
                            .color(c(t.table_primary_text))
                            .w(70.0),
                    )
                    .child(
                        text(reannounce)
                            .font(FONT_SM)
                            .color(c(t.table_secondary_text))
                            .w(110.0),
                    ),
            );
        }
    }

    col()
        .key("tab-trackers-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list)
}

fn peers_tab(s: &HydroxyUiState, compact: bool) -> El {
    let t = &s.theme;
    let Some(detail) = s.active_detail.as_ref() else {
        return loading_or_error(s, "peers");
    };

    let mut peers: Vec<&PeerStats> = detail.peer_list.iter().collect();
    let (sort_col, asc) = s.peers_sort;
    peers.sort_by(|a, b| {
        let ord = match sort_col {
            0 => a.country_code.cmp(&b.country_code),
            1 => a.endpoint().cmp(&b.endpoint()),
            2 => a.client_id.cmp(&b.client_id),
            3 => a.state.cmp(&b.state),
            4 => a
                .progress
                .partial_cmp(&b.progress)
                .unwrap_or(std::cmp::Ordering::Equal),
            5 => a
                .download_speed
                .partial_cmp(&b.download_speed)
                .unwrap_or(std::cmp::Ordering::Equal),
            6 => a
                .upload_speed
                .partial_cmp(&b.upload_speed)
                .unwrap_or(std::cmp::Ordering::Equal),
            _ => std::cmp::Ordering::Equal,
        };
        if asc { ord } else { ord.reverse() }
    });

    if peers.is_empty() {
        return el().w_full().grow(1.0).center().child(
            text("No active peers connected.")
                .font(FONT_SM)
                .color(c(t.details_empty_text)),
        );
    }

    let mut list = col().w_full().gap(if compact { 6.0 } else { 0.0 });
    if !compact {
        list = list.child(
            row()
                .w_full()
                .h(26.0)
                .px(8.0)
                .items_center()
                .fill(c(t.table_header_bg))
                .border_sides([0.0, 0.0, 1.0, 0.0], c(t.table_divider))
                .child(sortable_sub_header("Country", 110.0, 0, s.peers_sort, t, false))
                .child(sortable_sub_header("Endpoint", 170.0, 1, s.peers_sort, t, false))
                .child(sortable_sub_header("Client", 130.0, 2, s.peers_sort, t, false))
                .child(sortable_sub_header("State", 95.0, 3, s.peers_sort, t, false))
                .child(sortable_sub_header("Progress", 75.0, 4, s.peers_sort, t, false))
                .child(sortable_sub_header("Down Speed", 105.0, 5, s.peers_sort, t, false))
                .child(sortable_sub_header("Up Speed", 105.0, 6, s.peers_sort, t, false))
                .child(text("Connected").font(FONT_XS_BOLD).color(c(t.table_header_text)).w(80.0)),
        );
    }

    for (i, p) in peers.iter().enumerate() {
        let country_label = match (p.country_flag(), p.country_name(), p.country_code.as_deref()) {
            (Some(flag), Some(name), _) => format!("{flag} {name}"),
            (Some(flag), None, Some(code)) => format!("{flag} {code}"),
            (_, Some(name), _) => name.to_string(),
            (_, None, Some(code)) => code.to_string(),
            _ => "—".to_string(),
        };
        if compact {
            list = list.child(
                col()
                    .key(format!("peer-card-{i}"))
                    .w_full()
                    .padding(10.0)
                    .gap(4.0)
                    .radius(6.0)
                    .fill(c(t.data_card_bg))
                    .border(1.0, c(t.data_card_border))
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .child(
                                text(p.endpoint())
                                    .font(FONT_MONO_SM)
                                    .color(c(t.table_primary_text)),
                            )
                            .child(
                                text(country_label)
                                    .font(FONT_XS)
                                    .color(c(t.table_secondary_text)),
                            ),
                    )
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .child(
                                text(format!("{} • {:.0}%", p.client_id, p.progress * 100.0))
                                    .font(FONT_XS)
                                    .color(c(t.table_secondary_text)),
                            )
                            .child(
                                text(format!(
                                    "↓ {}  ↑ {}",
                                    format_speed(p.download_speed),
                                    format_speed(p.upload_speed)
                                ))
                                .font(FONT_XS_BOLD)
                                .color(c(t.download_speed)),
                            ),
                    ),
            );
        } else {
            let bg = if i % 2 == 1 {
                t.table_row_alt_bg
            } else {
                t.table_row_bg
            };
            list = list.child(
                row()
                    .key(format!("peer-row-{i}"))
                    .w_full()
                    .h(28.0)
                    .px(8.0)
                    .items_center()
                    .fill(c(bg))
                    .border_sides([0.0, 0.0, 1.0, 0.0], c(t.table_divider))
                    .child(
                        text(country_label)
                            .font(FONT_SM)
                            .color(c(t.table_primary_text))
                            .w(110.0)
                            .truncate(),
                    )
                    .child(
                        text(p.endpoint())
                            .font(FONT_MONO_SM)
                            .color(c(t.table_primary_text))
                            .w(170.0)
                            .truncate(),
                    )
                    .child(
                        text(p.client_id.clone())
                            .font(FONT_SM)
                            .color(c(t.table_secondary_text))
                            .w(130.0)
                            .truncate(),
                    )
                    .child(
                        text(p.state.clone())
                            .font(FONT_XS)
                            .color(c(t.table_secondary_text))
                            .w(95.0)
                            .truncate(),
                    )
                    .child(
                        text(format!("{:.1}%", p.progress * 100.0))
                            .font(FONT_SM)
                            .color(c(t.table_primary_text))
                            .w(75.0),
                    )
                    .child(
                        text(format_speed(p.download_speed))
                            .font(FONT_SM_SEMI)
                            .color(c(t.download_speed))
                            .w(105.0)
                            .truncate(),
                    )
                    .child(
                        text(format_speed(p.upload_speed))
                            .font(FONT_SM_SEMI)
                            .color(c(t.upload_speed))
                            .w(105.0)
                            .truncate(),
                    )
                    .child(
                        text(format_duration(p.connected_duration_secs))
                            .font(FONT_XS)
                            .color(c(t.table_secondary_text))
                            .w(80.0),
                    ),
            );
        }
    }

    col()
        .key("tab-peers-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list)
}

fn http_sources_tab(s: &HydroxyUiState, tor: &TorrentItem) -> El {
    let t = &s.theme;
    col()
        .w_full()
        .grow(1.0)
        .center()
        .gap(6.0)
        .child(
            text("HTTP / WebSeed Sources")
                .font(FONT_SM_SEMI)
                .color(c(t.table_primary_text)),
        )
        .child(
            text(format!(
                "Active WebSeeds (BEP 0019) for \"{}\" appear here when advertised by metadata.",
                tor.name
            ))
            .font(FONT_XS)
            .color(c(t.details_empty_text)),
        )
}

fn content_tab(s: &HydroxyUiState, tor: &TorrentItem) -> El {
    let t = &s.theme;
    let Some(detail) = s.active_detail.as_ref() else {
        return loading_or_error(s, "files");
    };
    if detail.files.is_empty() {
        return el().w_full().grow(1.0).center().child(
            text("File metadata is not yet available for this torrent.")
                .font(FONT_SM)
                .color(c(t.details_empty_text)),
        );
    }

    let roots = build_file_tree_from_items(&detail.files);
    let mut list = col().w_full();
    list = list.child(
        row()
            .w_full()
            .h(26.0)
            .px(8.0)
            .items_center()
            .fill(c(t.table_header_bg))
            .border_sides([0.0, 0.0, 1.0, 0.0], c(t.table_divider))
            .child(
                text("Name")
                    .font(FONT_XS_BOLD)
                    .color(c(t.table_header_text))
                    .grow(1.0),
            )
            .child(
                text("Size")
                    .font(FONT_XS_BOLD)
                    .color(c(t.table_header_text))
                    .w(90.0),
            )
            .child(
                text("Progress")
                    .font(FONT_XS_BOLD)
                    .color(c(t.table_header_text))
                    .w(80.0),
            )
            .child(
                text("Priority")
                    .font(FONT_XS_BOLD)
                    .color(c(t.table_header_text))
                    .w(95.0),
            ),
    );

    for node in &roots {
        list = render_file_node(list, s, &tor.info_hash, node, 0);
    }

    col()
        .key("tab-content-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list)
}

fn render_file_node(
    mut container: El,
    s: &HydroxyUiState,
    info_hash: &str,
    node: &FileTreeNode,
    depth: usize,
) -> El {
    let t = &s.theme;
    let is_expanded = !s.expanded_file_dirs.contains(&node.full_path);
    let sel = node.selection_state();
    let check_glyph = match sel {
        SelectionState::All => "☑",
        SelectionState::None => "☐",
        SelectionState::Mixed => "◩",
    };
    let prio_label = node.priority_label();
    let prio_color = match prio_label.to_ascii_lowercase().as_str() {
        "skip" => t.accent_red,
        "high" => t.accent_amber,
        "maximum" => t.accent_green,
        "mixed" => t.accent_purple,
        _ => t.table_secondary_text,
    };

    let next_toggle_level: u8 = if sel == SelectionState::None { 1 } else { 0 };
    let next_cycle_level: u8 = match prio_label.to_ascii_lowercase().as_str() {
        "skip" => 1,
        "normal" => 2,
        "high" => 3,
        _ => 0,
    };

    let ih_chk = info_hash.to_string();
    let ids_chk = node.file_ids();
    let ih_prio = info_hash.to_string();
    let ids_prio = node.file_ids();
    let dir_path = node.full_path.clone();

    let indent = 8.0 + (depth as f32) * 16.0;

    let mut r = row()
        .key(format!("file-node-{}", node.full_path))
        .w_full()
        .h(28.0)
        .pl(indent)
        .pr(8.0)
        .items_center()
        .gap(6.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], c(t.table_divider))
        .hover_fill(c(t.table_row_hover));

    if node.is_dir {
        r = r.child(
            el().key(format!("file-exp-{}", node.full_path))
                .size(16.0, 20.0)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if !s.expanded_file_dirs.remove(&dir_path) {
                        s.expanded_file_dirs.insert(dir_path.clone());
                    }
                })
                .child(
                    text(if is_expanded { "▾" } else { "▸" })
                        .font(FONT_XS)
                        .color(c(t.sidebar_icon)),
                ),
        );
    } else {
        r = r.child(el().w(16.0).h(1.0));
    }

    r = r
        .child(
            el().key(format!("file-chk-{}", node.full_path))
                .size(18.0, 20.0)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                    s.dispatch_file_priority(ih_chk.clone(), ids_chk.clone(), next_toggle_level, tx);
                })
                .child(
                    text(check_glyph)
                        .font(FONT_SM)
                        .color(c(if sel == SelectionState::None {
                            t.table_secondary_text
                        } else {
                            t.accent_green
                        })),
                ),
        )
        .child(
            text(format!(
                "{} {}",
                if node.is_dir { "▣" } else { "▫" },
                node.name
            ))
            .font(FONT_SM)
            .color(c(if sel == SelectionState::None {
                t.table_secondary_text
            } else {
                t.table_primary_text
            }))
            .grow(1.0)
            .truncate(),
        )
        .child(
            text(format_bytes(node.total_size()))
                .font(FONT_XS)
                .color(c(t.table_secondary_text))
                .w(90.0),
        )
        .child(
            text(format!("{:.1}%", node.effective_progress() * 100.0))
                .font(FONT_XS_BOLD)
                .color(c(t.table_primary_text))
                .w(80.0),
        )
        .child(
            row()
                .key(format!("file-prio-{}", node.full_path))
                .w(95.0)
                .h(22.0)
                .px(8.0)
                .items_center()
                .radius(4.0)
                .fill(c(t.data_card_bg))
                .hover_fill(c(t.popup_hover))
                .border(1.0, c(t.divider))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                    s.dispatch_file_priority(ih_prio.clone(), ids_prio.clone(), next_cycle_level, tx);
                })
                .child(text(prio_label).font(FONT_XS_BOLD).color(c(prio_color))),
        );

    container = container.child(r);
    if node.is_dir && is_expanded {
        for child in &node.children {
            container = render_file_node(container, s, info_hash, child, depth + 1);
        }
    }
    container
}

fn loading_or_error(s: &HydroxyUiState, label: &str) -> El {
    let t = &s.theme;
    let msg = if let Some(ref err) = s.detail_error {
        format!("Error loading {label}: {err}")
    } else if s.detail_loading {
        format!("Loading {label}…")
    } else {
        format!("No {label} data yet.")
    };
    el().w_full().grow(1.0).center().child(
        text(msg)
            .font(FONT_SM)
            .color(c(t.details_empty_text)),
    )
}

fn sortable_sub_header(
    title: &str,
    width: f32,
    col_idx: usize,
    current: (usize, bool),
    t: &HydroxyTheme,
    is_trackers: bool,
) -> El {
    let suffix = if current.0 == col_idx {
        if current.1 { " ▲" } else { " ▼" }
    } else {
        ""
    };
    row()
        .key(format!(
            "subth-{}-{col_idx}",
            if is_trackers { "tr" } else { "pr" }
        ))
        .w(width)
        .h_full()
        .items_center()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
            let slot = if is_trackers {
                &mut s.trackers_sort
            } else {
                &mut s.peers_sort
            };
            if slot.0 == col_idx {
                slot.1 = !slot.1;
            } else {
                slot.0 = col_idx;
                slot.1 = false;
            }
        })
        .child(
            text(format!("{title}{suffix}"))
                .font(FONT_XS_BOLD)
                .color(c(t.table_header_text)),
        )
}

fn metric_card(label: &str, value: &str, value_color: hydroxy_ui_core::Rgba, t: &HydroxyTheme) -> El {
    col()
        .grow(1.0)
        .shrink()
        .px(8.0)
        .py(6.0)
        .gap(2.0)
        .radius(6.0)
        .fill(c(t.data_card_bg))
        .border(1.0, c(t.data_card_border))
        .child(text(label).font(FONT_XS).color(c(t.data_label_text)))
        .child(
            text(value)
                .font(FONT_SM_SEMI)
                .color(c(value_color))
                .truncate(),
        )
}

fn kv_line(label: &str, value: &str, t: &HydroxyTheme, mono: bool) -> El {
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            text(format!("{label}:"))
                .font(FONT_XS)
                .color(c(t.data_label_text))
                .w(120.0),
        )
        .child(
            text(value)
                .font(if mono { FONT_MONO_SM } else { FONT_XS })
                .color(c(t.data_value_text))
                .grow(1.0)
                .truncate(),
        )
}
