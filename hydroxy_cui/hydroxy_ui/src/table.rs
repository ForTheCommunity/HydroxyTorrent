use hydroxy_ui_core::{
    ColumnKey, HydroxyTheme, TorrentItem, format_bytes, format_speed,
};
use rune::{
    Align, Cursor, Drag, El, Mods, Phase, ScrollPos, ScrollSpec, Shadow, Side, Tx, col, el, row,
    text,
};

use crate::state::{
    BulkTorrentAction, ContextMenuAnchor, ContextMenuKind, ContextMenuState, HydroxyUiState,
};
use crate::style::{
    FONT_MONO_SM, FONT_SM, FONT_SM_SEMI, FONT_XS_BOLD, c, c_alpha, h_divider, status_badge,
};

pub fn torrent_table_view(s: &HydroxyUiState) -> El {
    let t = &s.theme;
    let visible = s.visible_torrents();
    let total_width: f32 = s
        .column_order
        .iter()
        .map(|k| *s.column_widths.get(k).unwrap_or(&k.default_width()))
        .sum::<f32>()
        .max(640.0);

    // Sticky Header Row
    let mut header = row()
        .key("torrent-table-header")
        .w(total_width)
        .h(30.0)
        .items_center()
        .fill(c(t.table_header_bg))
        .border_sides([0.0, 0.0, 1.0, 0.0], c(t.table_divider));

    for (idx, &col_key) in s.column_order.iter().enumerate() {
        let width = *s.column_widths.get(&col_key).unwrap_or(&col_key.default_width());
        let sort_indicator = if s.sort.column == Some(col_key) {
            if s.sort.ascending { " ▲" } else { " ▼" }
        } else {
            ""
        };
        let label = format!("{}{}", col_key.label(), sort_indicator);

        let cell = row()
            .key(format!("th-{}", col_key.label()))
            .w(width)
            .h_full()
            .items_center()
            .border_sides([0.0, 1.0, 0.0, 0.0], c(t.table_column_separator))
            .child(
                row()
                    .key(format!("th-sort-{}", col_key.label()))
                    .grow(1.0)
                    .shrink()
                    .h_full()
                    .px(8.0)
                    .items_center()
                    .cursor(Cursor::Pointer)
                    .hover_fill(c(t.table_row_hover))
                    .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                        s.sort.toggle(col_key);
                    })
                    .on_secondary_press(move |s: &mut HydroxyUiState, press, _tx| {
                        s.theme_menu_open = false;
                        s.power_menu_open = false;
                        s.context_menu = Some(ContextMenuState {
                            anchor: ContextMenuAnchor::Point {
                                x: press.x,
                                y: press.y,
                            },
                            kind: ContextMenuKind::Column { col_idx: idx },
                        });
                    })
                    .child(
                        text(label)
                            .font(FONT_XS_BOLD)
                            .color(c(t.table_header_text))
                            .truncate(),
                    ),
            )
            // Column resize grip
            .child(
                el().key(format!("th-resize-{}", col_key.label()))
                    .w(6.0)
                    .h_full()
                    .cursor(Cursor::ResizeColumn)
                    .on_drag(move |s: &mut HydroxyUiState, drag: &mut Drag, tx: &mut Tx| {
                        match drag.phase {
                            Phase::Down => {
                                drag.data = *s
                                    .column_widths
                                    .get(&col_key)
                                    .unwrap_or(&col_key.default_width());
                            }
                            Phase::Move => {
                                let next = (drag.data + drag.dx).clamp(56.0, 620.0);
                                s.column_widths.insert(col_key, next);
                                tx.instant();
                            }
                            Phase::Up => {
                                if drag.cancelled() {
                                    s.column_widths.insert(col_key, drag.data);
                                }
                            }
                        }
                    }),
            );
        header = header.child(cell);
    }

    let body = if visible.is_empty() {
        let empty_msg = if s.torrents.is_empty() {
            if !s.initial_loaded && !s.headless_demo_mode {
                "Loading torrents…"
            } else {
                "No torrents yet. Click '+ Add' or drop a .torrent file to begin."
            }
        } else {
            "No torrents match the active filter or search."
        };
        el().w(total_width)
            .grow(1.0)
            .min_h(160.0)
            .center()
            .child(
                text(empty_msg)
                    .font(FONT_SM)
                    .color(c(t.table_secondary_text)),
            )
    } else {
        let mut rows = col().w(total_width);
        for (row_idx, item) in visible.iter().enumerate() {
            rows = rows.child(torrent_row(s, item, row_idx, total_width));
        }
        col()
            .key("torrent-table-rows")
            .w(total_width)
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
            .on_pointer_move_local(|s: &mut HydroxyUiState, p, tx| {
                s.table_pointer_pos = Some([p.window_x, p.window_y]);
                tx.live_only();
            })
            .on_hover_change(|s: &mut HydroxyUiState, inside, tx| {
                if !inside {
                    s.table_pointer_pos = None;
                }
                tx.live_only();
            })
            .on_layout_tx(|s: &mut HydroxyUiState, rect: [f32; 4], _tx: &mut Tx| {
                s.table_viewport_h = rect[3];
            })
            .on_scroll_offset_state(|s: &mut HydroxyUiState, pos: ScrollPos, _tx: &mut Tx| {
                s.table_scroll_y = pos.offset[1];
                s.table_scroll_y_max = pos.max[1];
                if pos.viewport[1] > 0.0 {
                    s.table_viewport_h = pos.viewport[1];
                }
            })
            .child(rows)
    };

    let viewport_w = s.table_viewport_w;
    let max_x = if s.table_scroll_x_max > 0.0 {
        s.table_scroll_x_max
    } else if viewport_w > 0.0 {
        (total_width - viewport_w).max(0.0)
    } else {
        (total_width - 960.0).max(0.0)
    };

    let content_h = (visible.len() as f32) * 32.0;
    let viewport_h = s.table_viewport_h;
    let max_y = if s.table_scroll_y_max > 0.0 {
        s.table_scroll_y_max
    } else if viewport_h > 0.0 {
        (content_h - viewport_h).max(0.0)
    } else {
        0.0
    };

    let scroll_area = col()
        .key("torrent-table-scroll-x")
        .grow(1.0)
        .shrink()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(c(t.table_row_bg))
        .scroll_x()
        .on_layout_tx(|s: &mut HydroxyUiState, rect: [f32; 4], _tx: &mut Tx| {
            s.table_viewport_w = rect[2];
        })
        .on_scroll_offset_state(|s: &mut HydroxyUiState, pos: ScrollPos, _tx: &mut Tx| {
            s.table_scroll_x = pos.offset[0];
            s.table_scroll_x_max = pos.max[0];
            if pos.viewport[0] > 0.0 {
                s.table_viewport_w = pos.viewport[0];
            }
        })
        .child(
            col()
                .w(total_width)
                .h_full()
                .min_h(0.0)
                .child(header)
                .child(body),
        );

    let mut table_row_area = row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(scroll_area);

    if max_y > 1.0 && viewport_h > 0.0 {
        table_row_area = table_row_area.child(vertical_scrollbar(
            s.table_scroll_y,
            max_y,
            viewport_h,
            content_h.max(viewport_h),
            t,
        ));
    }

    let mut outer = col()
        .key("torrent-table-container")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(table_row_area);

    if max_x > 1.0 {
        let eff_vp = if viewport_w > 0.0 { viewport_w } else { 960.0 };
        outer = outer.child(horizontal_scrollbar(
            s.table_scroll_x,
            max_x,
            eff_vp,
            total_width,
            t,
        ));
    }

    outer
}

fn horizontal_scrollbar(
    scroll_x: f32,
    max_x: f32,
    viewport_w: f32,
    total_w: f32,
    t: &HydroxyTheme,
) -> El {
    let thumb_frac = (viewport_w / total_w.max(1.0)).clamp(0.08, 1.0);
    let progress = (scroll_x / max_x.max(1.0)).clamp(0.0, 1.0);
    let left_frac = progress * (1.0 - thumb_frac);

    row()
        .key("torrent-table-hbar")
        .w_full()
        .h(14.0)
        .px(2.0)
        .gap(2.0)
        .items_center()
        .fill(c(t.table_header_bg))
        .border_sides([1.0, 0.0, 0.0, 0.0], c(t.table_divider))
        .child(
            el().key("torrent-table-hbar-left")
                .size(16.0, 12.0)
                .center()
                .radius(3.0)
                .hover_fill(c(t.popup_hover))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                    let next = (s.table_scroll_x - 180.0).clamp(0.0, max_x);
                    s.table_scroll_x = next;
                    tx.scroll_to_x("torrent-table-scroll-x", next);
                })
                .child(text("◂").font(FONT_XS_BOLD).color(c(t.table_secondary_text))),
        )
        .child(
            el().key("torrent-table-hbar-track")
                .grow(1.0)
                .h(8.0)
                .radius(4.0)
                .fill(c_alpha(t.divider, 0.45))
                .cursor(Cursor::Pointer)
                .on_drag(move |s: &mut HydroxyUiState, drag: &mut Drag, tx: &mut Tx| {
                    let track_w = drag.w.max(1.0);
                    let thumb_w = (track_w * thumb_frac).max(20.0).min(track_w);
                    let travel = (track_w - thumb_w).max(1.0);
                    let cur_thumb_left = (s.table_scroll_x / max_x.max(1.0)).clamp(0.0, 1.0) * travel;
                    match drag.phase {
                        Phase::Down => {
                            let hit_thumb = drag.x >= cur_thumb_left - 2.0
                                && drag.x <= cur_thumb_left + thumb_w + 2.0;
                            if hit_thumb {
                                drag.data = s.table_scroll_x;
                            } else {
                                let target_left = (drag.x - thumb_w * 0.5).clamp(0.0, travel);
                                let jumped = (target_left / travel) * max_x;
                                drag.data = jumped;
                                s.table_scroll_x = jumped;
                                tx.scroll_to_instant("torrent-table-scroll-x", jumped, 0.0);
                                tx.instant();
                            }
                        }
                        Phase::Move => {
                            let next = (drag.data + (drag.dx / travel) * max_x).clamp(0.0, max_x);
                            s.table_scroll_x = next;
                            tx.scroll_to_instant("torrent-table-scroll-x", next, 0.0);
                            tx.instant();
                        }
                        Phase::Up => {
                            if drag.cancelled() {
                                s.table_scroll_x = drag.data;
                                tx.scroll_to_instant("torrent-table-scroll-x", drag.data, 0.0);
                            }
                        }
                    }
                })
                .child(
                    el().key("torrent-table-hbar-thumb")
                        .absolute_frac(left_frac, 0.0)
                        .w_frac(thumb_frac)
                        .h_full()
                        .radius(4.0)
                        .fill(c_alpha(t.table_secondary_text, 0.65))
                        .hover_fill(c(t.accent_green)),
                ),
        )
        .child(
            el().key("torrent-table-hbar-right")
                .size(16.0, 12.0)
                .center()
                .radius(3.0)
                .hover_fill(c(t.popup_hover))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                    let next = (s.table_scroll_x + 180.0).clamp(0.0, max_x);
                    s.table_scroll_x = next;
                    tx.scroll_to_x("torrent-table-scroll-x", next);
                })
                .child(text("▸").font(FONT_XS_BOLD).color(c(t.table_secondary_text))),
        )
}

fn vertical_scrollbar(
    scroll_y: f32,
    max_y: f32,
    viewport_h: f32,
    content_h: f32,
    t: &HydroxyTheme,
) -> El {
    let thumb_frac = (viewport_h / content_h.max(1.0)).clamp(0.08, 1.0);
    let progress = (scroll_y / max_y.max(1.0)).clamp(0.0, 1.0);
    let top_frac = progress * (1.0 - thumb_frac);

    col()
        .key("torrent-table-vbar")
        .w(12.0)
        .h_full()
        .pt(32.0)
        .pb(2.0)
        .px(2.0)
        .fill(c(t.table_header_bg))
        .border_sides([0.0, 0.0, 0.0, 1.0], c(t.table_divider))
        .child(
            el().key("torrent-table-vbar-track")
                .w(8.0)
                .grow(1.0)
                .radius(4.0)
                .fill(c_alpha(t.divider, 0.45))
                .cursor(Cursor::Pointer)
                .on_drag(move |s: &mut HydroxyUiState, drag: &mut Drag, tx: &mut Tx| {
                    let track_h = drag.h.max(1.0);
                    let thumb_h = (track_h * thumb_frac).max(20.0).min(track_h);
                    let travel = (track_h - thumb_h).max(1.0);
                    let cur_top = (s.table_scroll_y / max_y.max(1.0)).clamp(0.0, 1.0) * travel;
                    match drag.phase {
                        Phase::Down => {
                            if drag.y >= cur_top - 2.0 && drag.y <= cur_top + thumb_h + 2.0 {
                                drag.data = s.table_scroll_y;
                            } else {
                                let target_top = (drag.y - thumb_h * 0.5).clamp(0.0, travel);
                                let jumped = (target_top / travel) * max_y;
                                drag.data = jumped;
                                s.table_scroll_y = jumped;
                                tx.scroll_to_instant("torrent-table-rows", 0.0, jumped);
                                tx.instant();
                            }
                        }
                        Phase::Move => {
                            let next = (drag.data + (drag.dy / travel) * max_y).clamp(0.0, max_y);
                            s.table_scroll_y = next;
                            tx.scroll_to_instant("torrent-table-rows", 0.0, next);
                            tx.instant();
                        }
                        Phase::Up => {
                            if drag.cancelled() {
                                s.table_scroll_y = drag.data;
                                tx.scroll_to_instant("torrent-table-rows", 0.0, drag.data);
                            }
                        }
                    }
                })
                .child(
                    el().key("torrent-table-vbar-thumb")
                        .absolute_frac(0.0, top_frac)
                        .w_full()
                        .h_frac(thumb_frac)
                        .radius(4.0)
                        .fill(c_alpha(t.table_secondary_text, 0.65))
                        .hover_fill(c(t.accent_green)),
                ),
        )
}

fn torrent_row(s: &HydroxyUiState, item: &TorrentItem, row_idx: usize, total_width: f32) -> El {
    let t = &s.theme;
    let is_selected = s.selected_hashes.contains(&item.info_hash);
    let bg = if is_selected {
        t.table_row_selected
    } else if row_idx % 2 == 1 {
        t.table_row_alt_bg
    } else {
        t.table_row_bg
    };

    let row_key = format!("trow-{}", item.info_hash);
    let row_key_click = row_key.clone();
    let ih_click = item.info_hash.clone();
    let ih_cmd = item.info_hash.clone();
    let ih_shift = item.info_hash.clone();
    let ih_ctx = item.info_hash.clone();

    let mut r = row()
        .key(row_key)
        .w(total_width)
        .h(32.0)
        .items_center()
        .fill(c(bg))
        .hover_fill(if is_selected {
            c(t.table_row_selected)
        } else {
            c(t.table_row_hover)
        })
        .border_sides([0.0, 0.0, 1.0, 0.0], c(t.table_divider))
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
            s.select_torrent(&ih_click, false, false, tx);
            let targets = s.selected_torrents();
            if !targets.is_empty() {
                s.theme_menu_open = false;
                s.power_menu_open = false;
                let anchor = match s.table_pointer_pos {
                    Some([x, y]) => ContextMenuAnchor::Point { x, y },
                    None => ContextMenuAnchor::ElementKey(row_key_click.clone()),
                };
                s.context_menu = Some(ContextMenuState {
                    anchor,
                    kind: ContextMenuKind::Torrent { targets },
                });
            }
        })
        .on_press_with(Mods::CMD, move |s: &mut HydroxyUiState, tx: &mut Tx| {
            s.select_torrent(&ih_cmd, true, false, tx);
        })
        .on_press_with(Mods::SHIFT, move |s: &mut HydroxyUiState, tx: &mut Tx| {
            s.select_torrent(&ih_shift, false, true, tx);
        })
        .on_secondary_press(move |s: &mut HydroxyUiState, press, tx| {
            if !s.selected_hashes.contains(&ih_ctx) {
                s.select_torrent(&ih_ctx, false, false, tx);
            }
            let targets = s.selected_torrents();
            if !targets.is_empty() {
                s.theme_menu_open = false;
                s.power_menu_open = false;
                s.context_menu = Some(ContextMenuState {
                    anchor: ContextMenuAnchor::Point {
                        x: press.x,
                        y: press.y,
                    },
                    kind: ContextMenuKind::Torrent { targets },
                });
            }
        });

    for &col_key in &s.column_order {
        let width = *s.column_widths.get(&col_key).unwrap_or(&col_key.default_width());
        r = r.child(render_cell(item, col_key, width, t));
    }
    r
}

fn render_cell(item: &TorrentItem, col_key: ColumnKey, width: f32, t: &HydroxyTheme) -> El {
    let base = row().w(width).h_full().px(8.0).items_center().clip_x();
    match col_key {
        ColumnKey::Name => {
            let prefix = if item.sequential { "≡ " } else { "" };
            base.child(
                text(format!("{prefix}{}", item.name))
                    .font(FONT_SM_SEMI)
                    .color(c(t.table_primary_text))
                    .grow(1.0)
                    .truncate(),
            )
        }
        ColumnKey::Storage => base.child(
            text(item.storage_key().to_string())
                .font(FONT_SM)
                .color(c(t.table_secondary_text))
                .truncate(),
        ),
        ColumnKey::Category => base.child(
            text(if item.category.is_empty() {
                "Uncategorized".to_string()
            } else {
                item.category.clone()
            })
            .font(FONT_SM)
            .color(c(t.table_secondary_text))
            .truncate(),
        ),
        ColumnKey::Size => base.child(
            text(format_bytes(item.size))
                .font(FONT_SM)
                .color(c(t.table_primary_text))
                .truncate(),
        ),
        ColumnKey::Progress => {
            let pct = item.progress_clamped() as f32;
            let bar_w = (width - 64.0).max(24.0);
            base.gap(6.0)
                .child(
                    el().w(bar_w)
                        .h(8.0)
                        .radius(4.0)
                        .clip_rounded(4.0)
                        .fill(c(t.table_progress_track))
                        .child(
                            el().w((bar_w * pct).clamp(0.0, bar_w))
                                .h_full()
                                .fill(c(t.table_progress_fill)),
                        ),
                )
                .child(
                    text(item.progress_percentage())
                        .font(FONT_XS_BOLD)
                        .color(c(t.table_primary_text)),
                )
        }
        ColumnKey::Status => base.child(status_badge(&item.status, t)),
        ColumnKey::Peers => base.child(
            text(item.peers.to_string())
                .font(FONT_SM)
                .color(c(t.table_primary_text)),
        ),
        ColumnKey::DownSpeed => base.child(
            text(format_speed(item.download_speed))
                .font(FONT_SM_SEMI)
                .color(c(if item.download_speed > 0.0 {
                    t.download_speed
                } else {
                    t.table_secondary_text
                }))
                .truncate(),
        ),
        ColumnKey::UpSpeed => base.child(
            text(format_speed(item.upload_speed))
                .font(FONT_SM_SEMI)
                .color(c(if item.upload_speed > 0.0 {
                    t.upload_speed
                } else {
                    t.table_secondary_text
                }))
                .truncate(),
        ),
        ColumnKey::Eta => base.child(
            text(item.eta_string())
                .font(FONT_SM)
                .color(c(t.table_secondary_text)),
        ),
        ColumnKey::Ratio => base.child(
            text(item.ratio_string())
                .font(FONT_SM)
                .color(c(t.table_primary_text)),
        ),
        ColumnKey::Downloaded => base.child(
            text(format_bytes(item.effective_downloaded()))
                .font(FONT_SM)
                .color(c(t.table_secondary_text))
                .truncate(),
        ),
        ColumnKey::Uploaded => base.child(
            text(format_bytes(item.uploaded))
                .font(FONT_SM)
                .color(c(t.table_secondary_text))
                .truncate(),
        ),
        ColumnKey::TotalPieces => base.child(
            text(item.total_pieces.to_string())
                .font(FONT_SM)
                .color(c(t.table_secondary_text)),
        ),
        ColumnKey::CompletedPieces => base.child(
            text(item.completed_pieces.to_string())
                .font(FONT_SM)
                .color(c(t.table_secondary_text)),
        ),
        ColumnKey::InfoHash => base.child(
            text(item.info_hash.clone())
                .font(FONT_MONO_SM)
                .color(c(t.table_secondary_text))
                .truncate(),
        ),
    }
}

/// In-window themed context menu overlay (works identically on Linux, macOS, Windows, Android, and Web).
pub fn context_menu_overlay(s: &HydroxyUiState) -> Option<El> {
    let menu = s.context_menu.as_ref()?;
    let t = &s.theme;

    let mut panel = col()
        .key("torrent-context-menu")
        .w(232.0)
        .padding(5.0)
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
        });

    panel = match &menu.anchor {
        ContextMenuAnchor::Point { x, y } => {
            panel.anchored_rect([*x, *y, 1.0, 1.0], Side::Bottom, Align::Start, 2.0)
        }
        ContextMenuAnchor::ElementKey(key) => {
            panel.anchored(key.clone(), Side::Bottom, Align::Start, 4.0)
        }
    };

    match &menu.kind {
        ContextMenuKind::Column { col_idx } => {
            let idx = *col_idx;
            let len = s.column_order.len();
            panel = panel
                .child(ctx_item(
                    "ctx-col-left",
                    "←",
                    "Move Column Left",
                    t.table_primary_text,
                    t.table_primary_text,
                    idx == 0,
                    t,
                    move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                        s.context_menu = None;
                        if idx > 0 && idx < s.column_order.len() {
                            s.column_order.swap(idx, idx - 1);
                        }
                    },
                ))
                .child(ctx_item(
                    "ctx-col-right",
                    "→",
                    "Move Column Right",
                    t.table_primary_text,
                    t.table_primary_text,
                    idx + 1 >= len,
                    t,
                    move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                        s.context_menu = None;
                        if idx + 1 < s.column_order.len() {
                            s.column_order.swap(idx, idx + 1);
                        }
                    },
                ))
                .child(el().w_full().py(3.0).child(h_divider(t)))
                .child(ctx_item(
                    "ctx-col-reset",
                    "↻",
                    "Reset Columns & Widths",
                    t.accent_blue,
                    t.table_primary_text,
                    false,
                    t,
                    |s: &mut HydroxyUiState, _tx: &mut Tx| {
                        s.context_menu = None;
                        s.column_order = ColumnKey::ALL_DEFAULT.to_vec();
                        for k in ColumnKey::ALL_DEFAULT {
                            s.column_widths.insert(k, k.default_width());
                        }
                    },
                ));
        }
        ContextMenuKind::Torrent { targets } => {
            if targets.is_empty() {
                return None;
            }
            let count = targets.len();
            let multi = count > 1;
            let first = &targets[0];
            let all_seq = targets.iter().all(|item| item.sequential);
            let hashes: Vec<String> = targets.iter().map(|item| item.info_hash.clone()).collect();

            if multi {
                let h_res = hashes.clone();
                let h_pau = hashes.clone();
                panel = panel
                    .child(ctx_item(
                        "ctx-resume",
                        "▶",
                        format!("Resume ({count})"),
                        t.accent_green,
                        t.table_primary_text,
                        false,
                        t,
                        move |s: &mut HydroxyUiState, tx: &mut Tx| {
                            s.context_menu = None;
                            s.dispatch_bulk_action(BulkTorrentAction::Resume, h_res.clone(), tx);
                        },
                    ))
                    .child(ctx_item(
                        "ctx-pause",
                        "❚❚",
                        format!("Stop ({count})"),
                        t.accent_amber,
                        t.table_primary_text,
                        false,
                        t,
                        move |s: &mut HydroxyUiState, tx: &mut Tx| {
                            s.context_menu = None;
                            s.dispatch_bulk_action(BulkTorrentAction::Pause, h_pau.clone(), tx);
                        },
                    ));
            } else if first.is_paused() {
                let h_res = hashes.clone();
                panel = panel.child(ctx_item(
                    "ctx-resume",
                    "▶",
                    "Resume",
                    t.accent_green,
                    t.table_primary_text,
                    false,
                    t,
                    move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        s.context_menu = None;
                        s.dispatch_bulk_action(BulkTorrentAction::Resume, h_res.clone(), tx);
                    },
                ));
            } else {
                let h_pau = hashes.clone();
                panel = panel.child(ctx_item(
                    "ctx-pause",
                    "❚❚",
                    "Stop",
                    t.accent_amber,
                    t.table_primary_text,
                    false,
                    t,
                    move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        s.context_menu = None;
                        s.dispatch_bulk_action(BulkTorrentAction::Pause, h_pau.clone(), tx);
                    },
                ));
            }

            let h_reann = hashes.clone();
            let t_rechk = targets.clone();
            panel = panel
                .child(el().w_full().py(3.0).child(h_divider(t)))
                .child(ctx_item(
                    "ctx-reannounce",
                    "↻",
                    if multi {
                        format!("Force Reannounce ({count})")
                    } else {
                        "Force Reannounce".to_string()
                    },
                    t.accent_amber,
                    t.table_primary_text,
                    false,
                    t,
                    move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        s.context_menu = None;
                        s.dispatch_bulk_action(BulkTorrentAction::Reannounce, h_reann.clone(), tx);
                    },
                ))
                .child(ctx_item(
                    "ctx-recheck",
                    "⟲",
                    if multi {
                        format!("Force Recheck ({count})…")
                    } else {
                        "Force Recheck…".to_string()
                    },
                    t.accent_blue,
                    t.table_primary_text,
                    false,
                    t,
                    move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                        s.context_menu = None;
                        s.open_recheck_modal(&t_rechk);
                    },
                ))
                .child(el().w_full().py(3.0).child(h_divider(t)));

            if multi {
                let h_seq_on = hashes.clone();
                let h_seq_off = hashes.clone();
                panel = panel
                    .child(ctx_item(
                        "ctx-seq-on",
                        "☑",
                        format!("Enable Sequential ({count})"),
                        t.accent_green,
                        t.table_primary_text,
                        false,
                        t,
                        move |s: &mut HydroxyUiState, tx: &mut Tx| {
                            s.context_menu = None;
                            s.dispatch_bulk_action(
                                BulkTorrentAction::SetSequential(true),
                                h_seq_on.clone(),
                                tx,
                            );
                        },
                    ))
                    .child(ctx_item(
                        "ctx-seq-off",
                        "☐",
                        format!("Disable Sequential ({count})"),
                        t.table_secondary_text,
                        t.table_primary_text,
                        false,
                        t,
                        move |s: &mut HydroxyUiState, tx: &mut Tx| {
                            s.context_menu = None;
                            s.dispatch_bulk_action(
                                BulkTorrentAction::SetSequential(false),
                                h_seq_off.clone(),
                                tx,
                            );
                        },
                    ));
            } else {
                let h_seq = hashes.clone();
                let next_seq = !all_seq;
                panel = panel.child(ctx_item(
                    "ctx-sequential",
                    if all_seq { "☑" } else { "☐" },
                    "Sequential Download",
                    if all_seq {
                        t.accent_green
                    } else {
                        t.table_secondary_text
                    },
                    t.table_primary_text,
                    false,
                    t,
                    move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        s.context_menu = None;
                        s.dispatch_bulk_action(
                            BulkTorrentAction::SetSequential(next_seq),
                            h_seq.clone(),
                            tx,
                        );
                    },
                ));
            }

            let t_limits = targets.clone();
            let h_copy = hashes.clone();
            let t_remove = targets.clone();
            panel = panel
                .child(ctx_item(
                    "ctx-limits",
                    "◈",
                    if multi {
                        format!("Edit Limits ({count})…")
                    } else {
                        "Edit Limits…".to_string()
                    },
                    t.accent_blue,
                    t.table_primary_text,
                    false,
                    t,
                    move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                        s.context_menu = None;
                        s.open_limits_modal(&t_limits);
                    },
                ))
                .child(ctx_item(
                    "ctx-copy-hash",
                    "≡",
                    if multi {
                        format!("Copy Info Hashes ({count})")
                    } else {
                        "Copy Info Hash".to_string()
                    },
                    t.table_secondary_text,
                    t.table_primary_text,
                    false,
                    t,
                    move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        s.context_menu = None;
                        tx.copy(h_copy.join("\n"));
                        s.show_toast("Info hash copied to clipboard", false, tx);
                    },
                ))
                .child(el().w_full().py(3.0).child(h_divider(t)))
                .child(ctx_item(
                    "ctx-remove",
                    "✕",
                    if multi {
                        format!("Remove ({count})…")
                    } else {
                        "Remove…".to_string()
                    },
                    t.accent_red,
                    t.accent_red,
                    false,
                    t,
                    move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                        s.context_menu = None;
                        s.open_delete_torrents_modal(&t_remove);
                    },
                ));
        }
    }

    Some(
        el().key("ctx-menu-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .on_press(|s: &mut HydroxyUiState| s.context_menu = None)
            .on_secondary_press(|s: &mut HydroxyUiState, _press, _tx| s.context_menu = None)
            .on_escape(|s: &mut HydroxyUiState, _tx: &mut Tx| s.context_menu = None)
            .child(panel),
    )
}

#[allow(clippy::too_many_arguments)]
fn ctx_item(
    key: &str,
    icon: &str,
    label: impl Into<String>,
    icon_color: hydroxy_ui_core::Rgba,
    text_color: hydroxy_ui_core::Rgba,
    disabled: bool,
    t: &HydroxyTheme,
    on_press: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    let mut item = row()
        .key(key)
        .w_full()
        .h(29.0)
        .px(10.0)
        .gap(9.0)
        .items_center()
        .radius(5.0)
        .fill(c_alpha(t.popup_bg, 0.0))
        .cursor(if disabled {
            Cursor::NotAllowed
        } else {
            Cursor::Pointer
        })
        .disabled(disabled)
        .child(
            el().w(16.0).center().child(
                text(icon)
                    .font(FONT_SM_SEMI)
                    .color(if disabled {
                        c_alpha(icon_color, 0.35)
                    } else {
                        c(icon_color)
                    }),
            ),
        )
        .child(
            text(label.into())
                .font(FONT_SM)
                .color(if disabled {
                    c_alpha(text_color, 0.4)
                } else {
                    c(text_color)
                })
                .grow(1.0)
                .truncate(),
        );
    if !disabled {
        item = item.hover_fill(c(t.popup_hover)).on_press(on_press);
    }
    item
}
