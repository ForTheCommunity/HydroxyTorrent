use std::collections::BTreeSet;

use hydroxy_ui_core::{
    CategoryNode, HydroxyTheme, Rgba, TorrentFilter, build_category_tree, count_statuses,
};
use rune::{Cursor, El, ScrollSpec, TextEdit, Tx, col, el, row, text};

use crate::state::{
    ActiveModal, CreateCategoryModalState, DeleteCategoryModalState, HydroxyUiState,
};
use crate::style::{
    FONT_SM, FONT_SM_SEMI, FONT_XS, FONT_XS_BOLD, c, c_alpha, h_divider,
};

pub fn sidebar_view(s: &HydroxyUiState) -> El {
    let t = &s.theme;
    let counts = count_statuses(&s.torrents);

    let mut storage_names = BTreeSet::<String>::new();
    for st in &s.storages {
        storage_names.insert(st.name.clone());
    }
    for tor in &s.torrents {
        storage_names.insert(tor.storage_key().to_string());
    }
    if storage_names.is_empty() {
        storage_names.insert("default".to_string());
    }

    let mut list = col().w_full().py(6.0).gap(1.0);

    // All Torrents
    list = list.child(sidebar_row(
        "sb-all",
        "All Torrents",
        "◈",
        Some(t.sidebar_selected_icon),
        counts.total,
        s.selected_filter == TorrentFilter::All,
        0,
        t,
        |s: &mut HydroxyUiState, _tx: &mut Tx| {
            s.selected_filter = TorrentFilter::All;
            s.mobile_drawer_open = false;
        },
    ));

    list = list.child(el().px(8.0).py(4.0).child(h_divider(t)));

    // STATUS section
    list = list.child(section_header(
        "sb-sec-status",
        "STATUS",
        s.status_expanded,
        t,
        |s: &mut HydroxyUiState, _tx: &mut Tx| s.status_expanded = !s.status_expanded,
    ));

    if s.status_expanded {
        let status_rows: [(&str, &str, &str, Rgba, usize, &str); 6] = [
            ("sb-st-dl", "Downloading", "↓", t.download_speed, counts.downloading, "downloading"),
            ("sb-st-stalled", "Stalled", "⏸", t.accent_amber, counts.stalled, "stalled"),
            ("sb-st-queued", "Queued", "⏳", t.accent_amber, counts.queued, "queued"),
            ("sb-st-seeding", "Seeding", "↑", t.upload_speed, counts.seeding, "seeding"),
            ("sb-st-completed", "Completed", "✓", t.accent_blue, counts.completed, "completed"),
            ("sb-st-paused", "Paused", "❚❚", t.accent_amber, counts.paused, "paused"),
        ];
        for (key, label, icon, color, count, filter_val) in status_rows {
            let target = TorrentFilter::Status(filter_val.to_string());
            let selected = s.selected_filter == target;
            list = list.child(sidebar_row(
                key,
                label,
                icon,
                Some(color),
                count,
                selected,
                1,
                t,
                move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    s.selected_filter = target.clone();
                    s.mobile_drawer_open = false;
                },
            ));
        }
        if counts.checking > 0 {
            let target = TorrentFilter::Status("checking".to_string());
            let selected = s.selected_filter == target;
            list = list.child(sidebar_row(
                "sb-st-checking",
                "Checking",
                "↻",
                Some(t.accent_amber),
                counts.checking,
                selected,
                1,
                t,
                move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    s.selected_filter = target.clone();
                    s.mobile_drawer_open = false;
                },
            ));
        }
    }

    list = list.child(el().px(8.0).py(4.0).child(h_divider(t)));

    // STORAGE DISKS section
    list = list.child(section_header(
        "sb-sec-storages",
        "STORAGE DISKS",
        s.storages_expanded,
        t,
        |s: &mut HydroxyUiState, _tx: &mut Tx| s.storages_expanded = !s.storages_expanded,
    ));

    if s.storages_expanded {
        for storage_name in &storage_names {
            list = list.child(storage_group(s, storage_name));
        }
    }

    col()
        .key("sidebar")
        .w(s.sidebar_width)
        .h_full()
        .min_h(0.0)
        .fill(c(t.sidebar_bg))
        .border_sides([0.0, 1.0, 0.0, 0.0], c(t.sidebar_border))
        .child(
            row()
                .w_full()
                .h(36.0)
                .px(12.0)
                .items_center()
                .gap(7.0)
                .fill(c(t.title_bar_bg))
                .border_sides([0.0, 0.0, 1.0, 0.0], c(t.sidebar_border))
                .child(text("▤").font(FONT_SM_SEMI).color(c(t.sidebar_selected_icon)))
                .child(
                    text("CATEGORIES")
                        .font(FONT_XS_BOLD)
                        .color(c(t.sidebar_header_text)),
                ),
        )
        .child(
            col()
                .key("sidebar-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(list),
        )
}

fn section_header(
    key: &str,
    title: &str,
    expanded: bool,
    t: &HydroxyTheme,
    on_toggle: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .w_full()
        .h(24.0)
        .px(10.0)
        .items_center()
        .gap(5.0)
        .cursor(Cursor::Pointer)
        .hover_fill(c(t.sidebar_item_hover))
        .on_press(on_toggle)
        .child(
            text(if expanded { "▾" } else { "▸" })
                .font(FONT_XS)
                .color(c(t.sidebar_icon)),
        )
        .child(
            text(title)
                .font(FONT_XS_BOLD)
                .color(c(t.sidebar_header_text)),
        )
}

fn storage_group(s: &HydroxyUiState, storage_name: &str) -> El {
    let t = &s.theme;
    let expanded = !s.collapsed_storages.contains(storage_name);
    let filter_target = TorrentFilter::Storage(storage_name.to_string());
    let is_selected = s.selected_filter == filter_target;

    let storage_torrents: Vec<&hydroxy_ui_core::TorrentItem> = s
        .torrents
        .iter()
        .filter(|tor| tor.storage_key() == storage_name)
        .collect();
    let storage_meta = s.storages.iter().find(|st| st.name == storage_name);
    let known_cats: Vec<String> = storage_meta
        .map(|st| st.categories.clone())
        .unwrap_or_default();
    let max_depth = storage_meta.map(|st| st.max_depth.max(1)).unwrap_or(3);
    let tree = build_category_tree(&known_cats, &storage_torrents);
    let uncat_count = storage_torrents
        .iter()
        .filter(|tor| tor.category.trim().is_empty())
        .count();

    let st_for_toggle = storage_name.to_string();
    let st_for_select = storage_name.to_string();
    let st_for_create = storage_name.to_string();

    let mut header = row()
        .key(format!("sb-storage-{storage_name}"))
        .w_full()
        .h(28.0)
        .pl(8.0)
        .pr(6.0)
        .items_center()
        .gap(4.0)
        .fill(if is_selected {
            c(t.sidebar_selected_item_bg)
        } else {
            c_alpha(t.sidebar_bg, 0.0)
        })
        .hover_fill(c(t.sidebar_item_hover))
        .border_sides(
            [0.0, 0.0, 0.0, if is_selected { 2.5 } else { 0.0 }],
            c(t.sidebar_selected_icon),
        )
        .child(
            el().key(format!("sb-st-exp-{storage_name}"))
                .size(18.0, 22.0)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if !s.collapsed_storages.remove(&st_for_toggle) {
                        s.collapsed_storages.insert(st_for_toggle.clone());
                    }
                })
                .child(
                    text(if expanded { "▾" } else { "▸" })
                        .font(FONT_XS)
                        .color(c(t.sidebar_icon)),
                ),
        )
        .child(
            row()
                .key(format!("sb-st-sel-{storage_name}"))
                .grow(1.0)
                .shrink()
                .h_full()
                .items_center()
                .gap(6.0)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    s.selected_filter = TorrentFilter::Storage(st_for_select.clone());
                    s.mobile_drawer_open = false;
                })
                .child(text("⛁").font(FONT_SM).color(if is_selected {
                    c(t.sidebar_selected_icon)
                } else {
                    c(t.accent_purple)
                }))
                .child(
                    text(storage_name.to_string())
                        .font(FONT_SM_SEMI)
                        .color(if is_selected {
                            c(t.sidebar_selected_item_text)
                        } else {
                            c(t.sidebar_item_text)
                        })
                        .grow(1.0)
                        .truncate(),
                )
                .child(count_badge(storage_torrents.len(), is_selected, t)),
        );

    if s.caps.supports_category_management {
        header = header.child(
            el().key(format!("sb-st-addcat-{storage_name}"))
                .size(20.0, 20.0)
                .center()
                .radius(4.0)
                .hover_fill(c(t.popup_hover))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    s.modal = ActiveModal::CreateCategory(CreateCategoryModalState {
                        storage: st_for_create.clone(),
                        parent_category: None,
                        max_depth,
                        name_edit: TextEdit::new(""),
                        is_submitting: false,
                        error: None,
                    });
                })
                .child(text("+").font(FONT_SM_SEMI).color(c(t.sidebar_icon))),
        );
    }

    let mut group = col().w_full().child(header);
    if expanded {
        if tree.is_empty() && uncat_count == 0 {
            group = group.child(
                el().pl(34.0).py(3.0).child(
                    text("No categories")
                        .font(FONT_XS)
                        .color(c_alpha(t.sidebar_item_text, 0.45)),
                ),
            );
        }
        for node in tree.values() {
            group = render_category_node(group, s, storage_name, node, 2, max_depth);
        }
        if uncat_count > 0 {
            let st_uncat = storage_name.to_string();
            let target = TorrentFilter::StorageCategory {
                storage: st_uncat.clone(),
                category: String::new(),
            };
            let selected = s.selected_filter == target;
            group = group.child(sidebar_row(
                &format!("sb-uncat-{storage_name}"),
                "Uncategorized",
                "○",
                Some(t.sidebar_icon),
                uncat_count,
                selected,
                2,
                t,
                move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    s.selected_filter = TorrentFilter::StorageCategory {
                        storage: st_uncat.clone(),
                        category: String::new(),
                    };
                    s.mobile_drawer_open = false;
                },
            ));
        }
    }
    group
}

fn render_category_node(
    mut container: El,
    s: &HydroxyUiState,
    storage_name: &str,
    node: &CategoryNode,
    depth: usize,
    max_depth: usize,
) -> El {
    let t = &s.theme;
    let has_children = !node.children.is_empty();
    let node_key = format!("{storage_name}:{}", node.full_path);
    let expanded = s.expanded_categories.contains(&node_key);
    let filter_target = TorrentFilter::StorageCategory {
        storage: storage_name.to_string(),
        category: node.full_path.clone(),
    };
    let is_selected = s.selected_filter == filter_target;
    let indent = ((depth as f32) * 13.0).clamp(6.0, 56.0);
    let current_depth = node.full_path.split('/').filter(|p| !p.is_empty()).count();

    let key_toggle = node_key.clone();
    let st_sel = storage_name.to_string();
    let path_sel = node.full_path.clone();

    let mut item = row()
        .key(format!("sb-cat-{node_key}"))
        .w_full()
        .h(26.0)
        .pl(indent)
        .pr(6.0)
        .items_center()
        .gap(3.0)
        .fill(if is_selected {
            c(t.sidebar_selected_item_bg)
        } else {
            c_alpha(t.sidebar_bg, 0.0)
        })
        .hover_fill(c(t.sidebar_item_hover))
        .border_sides(
            [0.0, 0.0, 0.0, if is_selected { 2.5 } else { 0.0 }],
            c(t.sidebar_selected_icon),
        );

    if has_children {
        item = item.child(
            el().key(format!("sb-cat-exp-{node_key}"))
                .size(16.0, 22.0)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if !s.expanded_categories.remove(&key_toggle) {
                        s.expanded_categories.insert(key_toggle.clone());
                    }
                })
                .child(
                    text(if expanded { "▾" } else { "▸" })
                        .font(FONT_XS)
                        .color(c(t.sidebar_icon)),
                ),
        );
    } else {
        item = item.child(el().w(16.0).h(1.0));
    }

    item = item.child(
        row()
            .key(format!("sb-cat-sel-{node_key}"))
            .grow(1.0)
            .shrink()
            .h_full()
            .items_center()
            .gap(5.0)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                s.selected_filter = TorrentFilter::StorageCategory {
                    storage: st_sel.clone(),
                    category: path_sel.clone(),
                };
                s.mobile_drawer_open = false;
            })
            .child(
                text(if has_children && expanded { "▤" } else { "▣" })
                    .font(FONT_XS)
                    .color(if is_selected {
                        c(t.sidebar_selected_icon)
                    } else {
                        c(t.accent_amber)
                    }),
            )
            .child(
                text(node.name.clone())
                    .font(if is_selected { FONT_SM_SEMI } else { FONT_SM })
                    .color(if is_selected {
                        c(t.sidebar_selected_item_text)
                    } else {
                        c(t.sidebar_item_text)
                    })
                    .grow(1.0)
                    .truncate(),
            )
            .child(count_badge(node.count, is_selected, t)),
    );

    if s.caps.supports_category_management {
        if current_depth < max_depth {
            let st_sub = storage_name.to_string();
            let parent_sub = node.full_path.clone();
            item = item.child(
                el().key(format!("sb-cat-add-{node_key}"))
                    .size(18.0, 18.0)
                    .center()
                    .radius(3.0)
                    .hover_fill(c(t.popup_hover))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                        s.modal = ActiveModal::CreateCategory(CreateCategoryModalState {
                            storage: st_sub.clone(),
                            parent_category: Some(parent_sub.clone()),
                            max_depth,
                            name_edit: TextEdit::new(""),
                            is_submitting: false,
                            error: None,
                        });
                    })
                    .child(text("+").font(FONT_XS_BOLD).color(c(t.sidebar_icon))),
            );
        }
        let st_del = storage_name.to_string();
        let cat_del = node.full_path.clone();
        let cnt = node.count;
        item = item.child(
            el().key(format!("sb-cat-del-{node_key}"))
                .size(18.0, 18.0)
                .center()
                .radius(3.0)
                .hover_fill(c(t.badge_error_bg))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    s.modal = ActiveModal::DeleteCategory(DeleteCategoryModalState {
                        storage: st_del.clone(),
                        category: cat_del.clone(),
                        torrent_count: cnt,
                        delete_files: false,
                        is_submitting: false,
                        error: None,
                    });
                })
                .child(text("×").font(FONT_XS_BOLD).color(c(t.accent_red))),
        );
    }

    container = container.child(item);
    if has_children && expanded {
        for child in node.children.values() {
            container = render_category_node(container, s, storage_name, child, depth + 1, max_depth);
        }
    }
    container
}

#[allow(clippy::too_many_arguments)]
fn sidebar_row(
    key: &str,
    label: &str,
    icon: &str,
    icon_color: Option<Rgba>,
    count: usize,
    is_selected: bool,
    depth: usize,
    t: &HydroxyTheme,
    on_tap: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    let indent = 10.0 + (depth as f32) * 12.0;
    row()
        .key(key)
        .w_full()
        .h(27.0)
        .pl(indent)
        .pr(8.0)
        .items_center()
        .gap(7.0)
        .fill(if is_selected {
            c(t.sidebar_selected_item_bg)
        } else {
            c_alpha(t.sidebar_bg, 0.0)
        })
        .hover_fill(c(t.sidebar_item_hover))
        .border_sides(
            [0.0, 0.0, 0.0, if is_selected { 2.5 } else { 0.0 }],
            c(t.sidebar_selected_icon),
        )
        .cursor(Cursor::Pointer)
        .on_press(on_tap)
        .child(
            text(icon)
                .font(FONT_SM)
                .color(c(if is_selected {
                    t.sidebar_selected_icon
                } else {
                    icon_color.unwrap_or(t.sidebar_icon)
                }))
                .w(14.0),
        )
        .child(
            text(label)
                .font(if is_selected { FONT_SM_SEMI } else { FONT_SM })
                .color(c(if is_selected {
                    t.sidebar_selected_item_text
                } else {
                    t.sidebar_item_text
                }))
                .grow(1.0)
                .truncate(),
        )
        .child(count_badge(count, is_selected, t))
}

fn count_badge(count: usize, selected: bool, t: &HydroxyTheme) -> El {
    el().px(6.0)
        .py(1.5)
        .radius(10.0)
        .fill(c(if selected {
            t.sidebar_selected_badge_bg
        } else {
            t.sidebar_badge_bg
        }))
        .child(
            text(count.to_string())
                .font(FONT_XS_BOLD)
                .color(c(if selected {
                    t.sidebar_selected_badge_text
                } else {
                    t.sidebar_badge_text
                })),
        )
}
