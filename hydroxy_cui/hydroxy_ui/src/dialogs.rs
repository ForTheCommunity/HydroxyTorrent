use hydroxy_ui_core::{
    FileTreeNode, HydroxyTheme, LogCategory, LogLevel, PickedTorrentFile, SelectionState,
    TorrentLimits, build_file_tree_from_preview, check_for_updates, format_bytes,
    parse_torrent_preview,
    updates::{
        HYDROXY_GITHUB_RELEASES_URL, HYDROXY_GITLAB_RELEASES_URL, HYDROXY_MATRIX_URL,
    },
};
use rune::{
    Cursor, El, FileDialogOptions, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input,
};

use crate::state::{
    AboutModalState, ActiveModal, AddSourceMode, AddTorrentModalState, BulkTorrentAction,
    CreateCategoryModalState, DeleteCategoryModalState, DeleteTorrentsModalState, HydroxyUiState,
    LimitsModalState, LogViewerModalState, RecheckConfirmModalState, spawn_async,
};
use crate::style::{
    FONT_LG, FONT_MD, FONT_MD_SEMI, FONT_MONO, FONT_MONO_SM, FONT_SM, FONT_SM_SEMI, FONT_XS,
    FONT_XS_BOLD, c, c_alpha, h_divider, logo_view, primary_button, secondary_button,
};

pub fn modal_overlay_view(s: &HydroxyUiState) -> Option<El> {
    let dialog = match &s.modal {
        ActiveModal::None => return None,
        ActiveModal::AddTorrent(m) => add_torrent_dialog(s, m),
        ActiveModal::TorrentLimits(m) => limits_dialog(s, m),
        ActiveModal::DeleteTorrents(m) => delete_torrents_dialog(s, m),
        ActiveModal::RecheckConfirm(m) => recheck_confirm_dialog(s, m),
        ActiveModal::CreateCategory(m) => create_category_dialog(s, m),
        ActiveModal::DeleteCategory(m) => delete_category_dialog(s, m),
        ActiveModal::LogViewer(m) => log_viewer_dialog(s, m),
        ActiveModal::About(m) => about_dialog(s, m),
        ActiveModal::ShutdownConfirm => shutdown_confirm_dialog(s),
    };

    Some(
        el().key("modal-backdrop")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .fill(rune::Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.55,
            })
            .modal(true, |s: &mut HydroxyUiState| s.close_modal())
            .on_escape(|s: &mut HydroxyUiState, _tx: &mut Tx| s.close_modal())
            .child(dialog),
    )
}

fn dialog_shell(key: &str, width: f32, max_h: f32, t: &HydroxyTheme) -> El {
    col()
        .key(key)
        .w(width)
        .max_w_full()
        .max_h(max_h)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(c(t.popup_bg))
        .border(1.0, c(t.popup_border))
}

fn dialog_header(title: &str, t: &HydroxyTheme) -> El {
    row()
        .w_full()
        .justify_between()
        .items_center()
        .child(text(title).font(FONT_LG).color(c(t.table_primary_text)))
        .child(
            el().key("modal-close-x")
                .size(26.0, 26.0)
                .center()
                .radius(6.0)
                .hover_fill(c(t.popup_hover))
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut HydroxyUiState, _tx: &mut Tx| s.close_modal())
                .child(text("×").font(FONT_LG).color(c(t.table_secondary_text))),
        )
}

fn error_banner(msg: &str, t: &HydroxyTheme) -> El {
    col()
        .w_full()
        .max_h(160.0)
        .padding(10.0)
        .radius(6.0)
        .clip_rounded(6.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .fill(c(t.badge_error_bg))
        .border(1.0, c_alpha(t.accent_red, 0.5))
        .child(
            text(msg)
                .font(FONT_SM)
                .color(c(t.accent_red))
                .w_full()
                .wrap_anywhere(),
        )
}

// =============================================================================
// 1. Add Torrent Dialog (Magnet + .torrent File + BEP 0009 Metadata Preview)
// =============================================================================

fn add_torrent_dialog(s: &HydroxyUiState, m: &AddTorrentModalState) -> El {
    let t = &s.theme;
    let mut box_el = dialog_shell("modal-add-torrent", 540.0, 620.0, t)
        .child(dialog_header("Add Torrent", t));

    // Mode switch tabs
    let tab_bar = row()
        .w_full()
        .gap(6.0)
        .child(mode_pill(
            "add-mode-magnet",
            "Magnet URI",
            m.mode == AddSourceMode::Magnet,
            t,
            |s: &mut HydroxyUiState, _tx: &mut Tx| {
                if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                    m.mode = AddSourceMode::Magnet;
                    m.error = None;
                }
            },
        ))
        .child(mode_pill(
            "add-mode-file",
            ".torrent File",
            m.mode == AddSourceMode::TorrentFile,
            t,
            |s: &mut HydroxyUiState, _tx: &mut Tx| {
                if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                    m.mode = AddSourceMode::TorrentFile;
                    m.error = None;
                }
            },
        ));
    box_el = box_el.child(tab_bar);

    if let Some(ref err) = m.error {
        box_el = box_el.child(error_banner(err, t));
    }

    // Source input section
    match m.mode {
        AddSourceMode::Magnet => {
            let magnet_input = col()
                .key("add-magnet-scroll")
                .w_full()
                .h(92.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .fill(c(t.search_bar_bg))
                .border(1.0, c(t.search_bar_border))
                .scroll(ScrollSpec { stick_bottom: false })
                .child(
                    text_input(&m.magnet_edit, FONT_MONO_SM)
                        .key("add-magnet-input")
                        .label("Magnet URI")
                        .placeholder(
                            "magnet:?xt=urn:btih:... (one per line for batch)",
                            c(t.search_bar_hint),
                        )
                        .color(c(t.search_bar_text))
                        .return_inserts_newline(true)
                        .wrap_anywhere()
                        .w_full()
                        .min_h(88.0)
                        .padding(8.0)
                        .on_edit_opt(|s: &mut HydroxyUiState| match &mut s.modal {
                            ActiveModal::AddTorrent(m) => Some(&mut m.magnet_edit),
                            _ => None,
                        }),
                );

            let fetch_btn = secondary_button(
                "add-fetch-meta",
                if m.is_fetching_metadata {
                    "Fetching metadata…"
                } else {
                    "Fetch File List (BEP 0009)"
                },
                t,
                |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    trigger_fetch_magnet_metadata(s);
                },
            );
            box_el = box_el.child(magnet_input).child(row().w_full().justify_end().child(fetch_btn));
        }
        AddSourceMode::TorrentFile => {
            let file_label = m
                .picked_file
                .as_ref()
                .map(|f| format!("{} ({})", f.file_name, format_bytes(f.bytes.len() as u64)))
                .unwrap_or_else(|| "No .torrent file selected".to_string());

            let pick_row = row()
                .w_full()
                .gap(8.0)
                .items_center()
                .padding(10.0)
                .radius(6.0)
                .fill(c(t.data_card_bg))
                .border(1.0, c(t.divider))
                .child(
                    text(file_label)
                        .font(FONT_SM)
                        .color(c(t.table_primary_text))
                        .grow(1.0)
                        .truncate(),
                )
                .child(secondary_button(
                    "add-pick-file",
                    "Browse .torrent…",
                    t,
                    |_s: &mut HydroxyUiState, tx: &mut Tx| {
                        let opts = FileDialogOptions {
                            title: "Select .torrent file".into(),
                            ..FileDialogOptions::default()
                        }
                        .filter("Torrent Files", &["torrent"]);
                        tx.pick_file(opts, |s: &mut HydroxyUiState, result, tx: &mut Tx| {
                            match result {
                                Ok(Some(handle)) => {
                                    let file_name = handle.name().to_string();
                                    let Some(app_handle) = s.app_handle.clone() else {
                                        if let Ok(bytes) = handle.read_bytes() {
                                            apply_picked_torrent_file(s, file_name, bytes);
                                        }
                                        return;
                                    };
                                    spawn_async(async move {
                                        let read_res = {
                                            #[cfg(not(target_arch = "wasm32"))]
                                            {
                                                handle.read_bytes().map_err(|e| e.to_string())
                                            }
                                            #[cfg(target_arch = "wasm32")]
                                            {
                                                handle.read().await.map_err(|e| e.to_string())
                                            }
                                        };
                                        app_handle.update(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                                            match read_res {
                                                Ok(bytes) => apply_picked_torrent_file(s, file_name, bytes),
                                                Err(e) => {
                                                    if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                                                        m.error = Some(format!("Could not read file: {e}"));
                                                    }
                                                }
                                            }
                                        });
                                    });
                                }
                                Ok(None) => {}
                                Err(e) => {
                                    if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                                        m.error = Some(format!("File picker error: {e}"));
                                    }
                                    s.show_toast(format!("Picker error: {e}"), true, tx);
                                }
                            }
                        });
                    },
                ));
            box_el = box_el.child(pick_row);
        }
    }

    // Storage target chips & Category input
    let mut storage_chips = row().w_full().gap(6.0).items_center();
    storage_chips = storage_chips.child(
        text("Storage:")
            .font(FONT_XS_BOLD)
            .color(c(t.data_label_text))
            .w(68.0),
    );
    let storage_names: Vec<String> = if s.storages.is_empty() {
        vec!["default".to_string()]
    } else {
        s.storages.iter().map(|st| st.name.clone()).collect()
    };
    for st_name in storage_names {
        let active = m.storage == st_name;
        let name_clone = st_name.clone();
        storage_chips = storage_chips.child(
            row()
                .key(format!("add-st-{st_name}"))
                .h(24.0)
                .px(8.0)
                .items_center()
                .radius(5.0)
                .fill(c(if active {
                    t.sidebar_selected_badge_bg
                } else {
                    t.data_card_bg
                }))
                .border(
                    1.0,
                    c(if active { t.accent_green } else { t.divider }),
                )
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                        m.storage = name_clone.clone();
                    }
                })
                .child(
                    text(st_name)
                        .font(FONT_XS_BOLD)
                        .color(c(if active {
                            t.accent_green
                        } else {
                            t.table_primary_text
                        })),
                ),
        );
    }

    let category_row = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            text("Category:")
                .font(FONT_XS_BOLD)
                .color(c(t.data_label_text))
                .w(68.0),
        )
        .child(
            text_input(&m.category_edit, FONT_SM)
                .key("add-category-input")
                .label("Category")
                .placeholder("Uncategorized or Linux/ISOs", c(t.search_bar_hint))
                .color(c(t.search_bar_text))
                .single_line()
                .align_y(rune::Align::Center)
                .grow(1.0)
                .h(30.0)
                .px(8.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .fill(c(t.search_bar_bg))
                .border(1.0, c(t.search_bar_border))
                .on_edit_opt(|s: &mut HydroxyUiState| match &mut s.modal {
                    ActiveModal::AddTorrent(m) => Some(&mut m.category_edit),
                    _ => None,
                }),
        );

    let seq_row = row()
        .key("add-seq-toggle")
        .w_full()
        .items_center()
        .gap(8.0)
        .cursor(Cursor::Pointer)
        .on_press(|s: &mut HydroxyUiState, _tx: &mut Tx| {
            if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                m.sequential = !m.sequential;
            }
        })
        .child(
            text(if m.sequential { "☑" } else { "☐" })
                .font(FONT_MD)
                .color(c(if m.sequential {
                    t.accent_green
                } else {
                    t.table_secondary_text
                })),
        )
        .child(
            text("Download in sequential order (first/last pieces first)")
                .font(FONT_SM)
                .color(c(t.table_primary_text)),
        );

    box_el = box_el
        .child(storage_chips)
        .child(category_row)
        .child(seq_row);

    // Optional parsed file tree preview
    if let Some(ref preview) = m.preview {
        let tree = build_file_tree_from_preview(preview);
        let mut tree_list = col().w_full();
        for node in &tree {
            tree_list = render_preview_file_node(tree_list, node, &m.file_priorities, &m.expanded_dirs, 0, t);
        }
        box_el = box_el
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        text(format!(
                            "Files ({}) — {}",
                            preview.files.len(),
                            format_bytes(preview.total_size())
                        ))
                        .font(FONT_XS_BOLD)
                        .color(c(t.table_primary_text)),
                    )
                    .child(
                        row()
                            .gap(6.0)
                            .child(mini_chip("add-sel-all", "Select All", t, |s: &mut HydroxyUiState, _| {
                                if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                                    for p in &mut m.file_priorities {
                                        if *p == 0 {
                                            *p = 1;
                                        }
                                    }
                                }
                            }))
                            .child(mini_chip("add-sel-none", "Deselect All", t, |s: &mut HydroxyUiState, _| {
                                if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                                    for p in &mut m.file_priorities {
                                        *p = 0;
                                    }
                                }
                            })),
                    ),
            )
            .child(
                col()
                    .key("add-preview-files-scroll")
                    .w_full()
                    .h(160.0)
                    .radius(6.0)
                    .fill(c(t.details_content_bg))
                    .border(1.0, c(t.divider))
                    .scroll(ScrollSpec { stick_bottom: false })
                    .child(tree_list),
            );
    }

    let can_submit = !m.is_submitting
        && match m.mode {
            AddSourceMode::Magnet => !m.magnet_edit.text.trim().is_empty(),
            AddSourceMode::TorrentFile => m.picked_file.is_some(),
        };

    box_el.child(
        row()
            .w_full()
            .justify_end()
            .gap(8.0)
            .child(secondary_button("add-cancel", "Cancel", t, |s: &mut HydroxyUiState, _| {
                s.close_modal();
            }))
            .child(primary_button(
                "add-submit",
                if m.is_submitting { "Adding…" } else { "Add Torrent" },
                t,
                !can_submit,
                |s: &mut HydroxyUiState, tx: &mut Tx| submit_add_torrent(s, tx),
            )),
    )
}

fn render_preview_file_node(
    mut container: El,
    node: &FileTreeNode,
    priorities: &[u8],
    expanded_dirs: &std::collections::HashSet<String>,
    depth: usize,
    t: &HydroxyTheme,
) -> El {
    let is_expanded = !expanded_dirs.contains(&node.full_path);
    let sel = node.selection_state_from_priorities(priorities);
    let check = match sel {
        SelectionState::All => "☑",
        SelectionState::None => "☐",
        SelectionState::Mixed => "◩",
    };
    let next_lvl: u8 = if sel == SelectionState::None { 1 } else { 0 };
    let ids = node.file_ids();
    let prio_str = node.priority_label_from_slice(priorities);
    let dir_path = node.full_path.clone();

    let mut r = row()
        .key(format!("add-fn-{}", node.full_path))
        .w_full()
        .h(25.0)
        .pl(8.0 + (depth as f32) * 14.0)
        .pr(8.0)
        .items_center()
        .gap(5.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], c(t.table_divider));

    if node.is_dir {
        r = r.child(
            el().size(14.0, 18.0)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if let ActiveModal::AddTorrent(ref mut m) = s.modal
                        && !m.expanded_dirs.remove(&dir_path)
                    {
                        m.expanded_dirs.insert(dir_path.clone());
                    }
                })
                .child(
                    text(if is_expanded { "▾" } else { "▸" })
                        .font(FONT_XS)
                        .color(c(t.sidebar_icon)),
                ),
        );
    }

    r = r
        .child(
            el().size(16.0, 18.0)
                .center()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                        for &id in &ids {
                            if let Some(slot) = m.file_priorities.get_mut(id) {
                                *slot = next_lvl;
                            }
                        }
                    }
                })
                .child(text(check).font(FONT_SM).color(c(t.accent_green))),
        )
        .child(
            text(node.name.clone())
                .font(FONT_XS)
                .color(c(t.table_primary_text))
                .grow(1.0)
                .truncate(),
        )
        .child(
            text(format_bytes(node.total_size()))
                .font(FONT_XS)
                .color(c(t.table_secondary_text))
                .w(72.0),
        )
        .child(
            text(prio_str)
                .font(FONT_XS_BOLD)
                .color(c(t.table_secondary_text))
                .w(56.0),
        );

    container = container.child(r);
    if node.is_dir && is_expanded {
        for ch in &node.children {
            container = render_preview_file_node(container, ch, priorities, expanded_dirs, depth + 1, t);
        }
    }
    container
}

fn apply_picked_torrent_file(s: &mut HydroxyUiState, file_name: String, bytes: Vec<u8>) {
    if let ActiveModal::AddTorrent(ref mut m) = s.modal {
        let preview = parse_torrent_preview(&bytes);
        if let Some(ref p) = preview {
            m.file_priorities = vec![1u8; p.total_file_count.max(1)];
            m.error = None;
        } else {
            m.file_priorities.clear();
            m.error = Some("Selected file is not a valid bencoded .torrent file.".to_string());
        }
        m.preview = preview;
        m.picked_file = Some(PickedTorrentFile { file_name, bytes });
    }
}

fn trigger_fetch_magnet_metadata(s: &mut HydroxyUiState) {
    let ActiveModal::AddTorrent(ref mut m) = s.modal else {
        return;
    };
    let uri = m.magnet_edit.text.trim().lines().next().unwrap_or("").trim().to_string();
    if uri.is_empty() {
        m.error = Some("Enter a magnet:? URI first.".to_string());
        return;
    }
    let (Some(backend), Some(handle)) = (s.backend.clone(), s.app_handle.clone()) else {
        return;
    };
    m.is_fetching_metadata = true;
    m.error = None;
    spawn_async(async move {
        let res = backend.fetch_magnet_metadata(uri, 30).await;
        handle.update(move |s: &mut HydroxyUiState, _tx: &mut Tx| {
            if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                m.is_fetching_metadata = false;
                match res {
                    Ok(bytes) => {
                        let name = parse_torrent_preview(&bytes)
                            .map(|p| format!("{}.torrent", p.name))
                            .unwrap_or_else(|| "magnet.torrent".to_string());
                        apply_picked_torrent_file(s, name, bytes);
                        if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                            m.mode = AddSourceMode::TorrentFile;
                        }
                    }
                    Err(err) => m.error = Some(err),
                }
            }
        });
    });
}

fn submit_add_torrent(s: &mut HydroxyUiState, tx: &mut Tx) {
    let ActiveModal::AddTorrent(ref mut m) = s.modal else {
        return;
    };
    if m.is_submitting {
        return;
    }
    let storage = m.storage.clone();
    let category = {
        let raw = m.category_edit.text.trim();
        if raw.is_empty() {
            "Uncategorized".to_string()
        } else {
            raw.to_string()
        }
    };
    let sequential = m.sequential;
    let mode = m.mode;
    let magnet_text = m.magnet_edit.text.trim().to_string();
    let picked = m.picked_file.clone();
    let priorities = if m.preview.is_some() && !m.file_priorities.is_empty() {
        Some(m.file_priorities.clone())
    } else {
        None
    };

    if s.headless_demo_mode {
        s.close_modal();
        s.show_toast("Torrent added (demo mode)", false, tx);
        return;
    }

    let (Some(backend), Some(handle)) = (s.backend.clone(), s.app_handle.clone()) else {
        return;
    };
    m.is_submitting = true;
    m.error = None;

    spawn_async(async move {
        let res = match mode {
            AddSourceMode::Magnet => {
                backend
                    .add_magnet(magnet_text, storage, category, sequential)
                    .await
            }
            AddSourceMode::TorrentFile => match picked {
                Some(file) => {
                    backend
                        .add_torrent_bytes(
                            file.file_name,
                            file.bytes,
                            storage,
                            category,
                            sequential,
                            priorities,
                        )
                        .await
                }
                None => Err("Please select a .torrent file.".to_string()),
            },
        };
        handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| match res {
            Ok(_) => {
                s.close_modal();
                s.show_toast("Torrent added successfully", false, tx);
                s.trigger_torrents_fetch(tx);
                s.trigger_storages_fetch(tx);
                s.drain_incoming_links(tx);
            }
            Err(err) => {
                if let ActiveModal::AddTorrent(ref mut m) = s.modal {
                    m.is_submitting = false;
                    m.error = Some(err);
                }
            }
        });
    });
}

// =============================================================================
// 2. Torrent Limits Dialog
// =============================================================================

fn limits_dialog(s: &HydroxyUiState, m: &LimitsModalState) -> El {
    let t = &s.theme;
    dialog_shell("modal-limits", 400.0, 420.0, t)
        .child(dialog_header(&m.title, t))
        .child(
            text(m.subtitle.clone())
                .font(FONT_XS)
                .color(c(t.table_secondary_text))
                .w_full()
                .truncate(),
        )
        .child(labeled_number_field(
            "limits-dl",
            "Max Download Speed (KB/s — 0 = Unlimited)",
            &m.dl_edit,
            t,
            |s: &mut HydroxyUiState| match &mut s.modal {
                ActiveModal::TorrentLimits(m) => Some(&mut m.dl_edit),
                _ => None,
            },
        ))
        .child(labeled_number_field(
            "limits-ul",
            "Max Upload Speed (KB/s — 0 = Unlimited)",
            &m.ul_edit,
            t,
            |s: &mut HydroxyUiState| match &mut s.modal {
                ActiveModal::TorrentLimits(m) => Some(&mut m.ul_edit),
                _ => None,
            },
        ))
        .child(labeled_number_field(
            "limits-peers",
            "Max Peer Connections (0 = Global Default)",
            &m.peers_edit,
            t,
            |s: &mut HydroxyUiState| match &mut s.modal {
                ActiveModal::TorrentLimits(m) => Some(&mut m.peers_edit),
                _ => None,
            },
        ))
        .child(
            row()
                .w_full()
                .justify_between()
                .child(secondary_button("limits-reset", "Reset", t, |s: &mut HydroxyUiState, _| {
                    if let ActiveModal::TorrentLimits(ref mut m) = s.modal {
                        m.dl_edit = TextEdit::new("0");
                        m.ul_edit = TextEdit::new("0");
                        m.peers_edit = TextEdit::new("0");
                    }
                }))
                .child(
                    row()
                        .gap(8.0)
                        .child(secondary_button("limits-cancel", "Cancel", t, |s: &mut HydroxyUiState, _| {
                            s.close_modal();
                        }))
                        .child(primary_button("limits-save", "Save", t, false, |s: &mut HydroxyUiState, tx: &mut Tx| {
                            let ActiveModal::TorrentLimits(ref m) = s.modal else {
                                return;
                            };
                            let limits = TorrentLimits {
                                max_download_speed_kbps: m.dl_edit.text.trim().parse::<u64>().unwrap_or(0).min(100_000_000),
                                max_upload_speed_kbps: m.ul_edit.text.trim().parse::<u64>().unwrap_or(0).min(100_000_000),
                                max_peers: m.peers_edit.text.trim().parse::<usize>().unwrap_or(0).min(10_000),
                            };
                            let hashes = m.hashes.clone();
                            s.dispatch_set_limits(hashes, limits, tx);
                        })),
                ),
        )
}

fn labeled_number_field(
    key: &str,
    label: &str,
    edit: &TextEdit,
    t: &HydroxyTheme,
    lens: impl for<'a> Fn(&'a mut HydroxyUiState) -> Option<&'a mut TextEdit> + 'static,
) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(text(label).font(FONT_XS).color(c(t.data_label_text)))
        .child(
            text_input(edit, FONT_MD)
                .key(key)
                .label(label)
                .color(c(t.search_bar_text))
                .single_line()
                .align_y(rune::Align::Center)
                .w_full()
                .h(34.0)
                .px(10.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .fill(c(t.search_bar_bg))
                .border(1.0, c(t.search_bar_border))
                .on_edit_opt(lens),
        )
}

// =============================================================================
// 3. Remove Torrent Dialog
// =============================================================================

fn delete_torrents_dialog(s: &HydroxyUiState, m: &DeleteTorrentsModalState) -> El {
    let t = &s.theme;
    dialog_shell("modal-delete-torrents", 440.0, 420.0, t)
        .child(dialog_header(&m.title, t))
        .child(error_banner(&m.description, t))
        .child(
            row()
                .key("del-files-checkbox")
                .w_full()
                .gap(8.0)
                .items_center()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut HydroxyUiState, _tx: &mut Tx| {
                    if let ActiveModal::DeleteTorrents(ref mut m) = s.modal {
                        m.delete_files = !m.delete_files;
                    }
                })
                .child(
                    text(if m.delete_files { "☑" } else { "☐" })
                        .font(FONT_MD)
                        .color(c(if m.delete_files {
                            t.accent_red
                        } else {
                            t.table_secondary_text
                        })),
                )
                .child(
                    text("Also permanently delete downloaded files from disk")
                        .font(FONT_SM)
                        .color(c(if m.delete_files {
                            t.accent_red
                        } else {
                            t.table_primary_text
                        }))
                        .grow(1.0)
                        .wrap(),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(secondary_button(
                    "del-cancel",
                    "Cancel",
                    t,
                    |s: &mut HydroxyUiState, _| s.close_modal(),
                ))
                .child(danger_button(
                    "del-confirm",
                    if m.is_submitting {
                        "Removing…"
                    } else {
                        "Remove"
                    },
                    m.is_submitting,
                    t,
                    |s: &mut HydroxyUiState, tx: &mut Tx| s.confirm_delete_torrents(tx),
                )),
        )
}

fn danger_button(
    key: &str,
    label: &str,
    disabled: bool,
    t: &HydroxyTheme,
    on_press: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    let mut btn = row()
        .key(key)
        .h(34.0)
        .px(16.0)
        .center()
        .radius(7.0)
        .fill(if disabled {
            c_alpha(t.accent_red, 0.45)
        } else {
            c(t.accent_red)
        })
        .cursor(if disabled {
            Cursor::NotAllowed
        } else {
            Cursor::Pointer
        })
        .disabled(disabled)
        .child(
            text(label)
                .font(FONT_MD_SEMI)
                .color(rune::Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                }),
        );
    if !disabled {
        btn = btn.on_press(on_press);
    }
    btn
}

// =============================================================================
// 3b. Force Recheck Confirmation Dialog
// =============================================================================

fn recheck_confirm_dialog(s: &HydroxyUiState, m: &RecheckConfirmModalState) -> El {
    let t = &s.theme;
    let hashes = m.hashes.clone();
    dialog_shell("modal-recheck-confirm", 420.0, 260.0, t)
        .child(dialog_header(&m.title, t))
        .child(
            col()
                .w_full()
                .max_h(140.0)
                .clip_rounded(4.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(
                    text(m.description.clone())
                        .font(FONT_SM)
                        .color(c(t.table_secondary_text))
                        .w_full()
                        .wrap_anywhere(),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(secondary_button(
                    "recheck-cancel",
                    "Cancel",
                    t,
                    |s: &mut HydroxyUiState, _| s.close_modal(),
                ))
                .child(primary_button(
                    "recheck-confirm",
                    "Force Recheck",
                    t,
                    false,
                    move |s: &mut HydroxyUiState, tx: &mut Tx| {
                        s.close_modal();
                        s.dispatch_bulk_action(BulkTorrentAction::Recheck, hashes.clone(), tx);
                    },
                )),
        )
}

// =============================================================================
// 4. Category Create & Delete Dialogs
// =============================================================================

fn create_category_dialog(s: &HydroxyUiState, m: &CreateCategoryModalState) -> El {
    let t = &s.theme;
    let is_sub = m.parent_category.as_deref().is_some_and(|p| !p.is_empty());
    let path_preview = match m.parent_category.as_deref() {
        Some(parent) if !parent.is_empty() => format!("{} / {parent} / …", m.storage),
        _ => format!("{} / …", m.storage),
    };

    let mut box_el = dialog_shell("modal-create-cat", 410.0, 340.0, t)
        .child(dialog_header(
            if is_sub { "New Subcategory" } else { "New Category" },
            t,
        ))
        .child(
            el().w_full()
                .padding(8.0)
                .radius(6.0)
                .fill(c(t.data_card_bg))
                .border(1.0, c(t.divider))
                .child(
                    text(path_preview)
                        .font(FONT_MONO_SM)
                        .color(c(t.table_secondary_text)),
                ),
        );

    if let Some(ref err) = m.error {
        box_el = box_el.child(error_banner(err, t));
    }

    box_el
        .child(
            text_input(&m.name_edit, FONT_MD)
                .key("create-cat-input")
                .label("Category Name")
                .placeholder(
                    if is_sub {
                        "e.g. Season 1"
                    } else {
                        "e.g. Linux or Movies/Sci-Fi"
                    },
                    c(t.search_bar_hint),
                )
                .color(c(t.search_bar_text))
                .single_line()
                .align_y(rune::Align::Center)
                .w_full()
                .h(34.0)
                .px(10.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .fill(c(t.search_bar_bg))
                .border(1.0, c(t.search_bar_border))
                .on_edit_opt(|s: &mut HydroxyUiState| match &mut s.modal {
                    ActiveModal::CreateCategory(m) => Some(&mut m.name_edit),
                    _ => None,
                })
                .on_submit(|s: &mut HydroxyUiState, tx: &mut Tx| submit_create_category(s, tx)),
        )
        .child(
            text(format!(
                "Use \"/\" for nested folders (max depth: {}).",
                m.max_depth
            ))
            .font(FONT_XS)
            .color(c(t.table_secondary_text)),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(secondary_button("cat-cancel", "Cancel", t, |s: &mut HydroxyUiState, _| {
                    s.close_modal();
                }))
                .child(primary_button(
                    "cat-submit",
                    if m.is_submitting { "Creating…" } else { "Create" },
                    t,
                    m.is_submitting,
                    |s: &mut HydroxyUiState, tx: &mut Tx| submit_create_category(s, tx),
                )),
        )
}

fn submit_create_category(s: &mut HydroxyUiState, _tx: &mut Tx) {
    let ActiveModal::CreateCategory(ref mut m) = s.modal else {
        return;
    };
    if m.is_submitting {
        return;
    }
    let clean_in = m
        .name_edit
        .text
        .trim()
        .replace('\\', "/")
        .trim_matches('/')
        .to_string();
    let full = match m.parent_category.as_deref() {
        Some(p) if !p.trim().is_empty() && !clean_in.is_empty() => format!("{}/{clean_in}", p.trim()),
        _ => clean_in.clone(),
    };
    let segs: Vec<&str> = full.split('/').filter(|seg| !seg.trim().is_empty()).collect();
    if clean_in.is_empty() || segs.is_empty() {
        m.error = Some("Category name cannot be empty.".to_string());
        return;
    }
    if segs.len() > m.max_depth {
        m.error = Some(format!(
            "Nesting depth ({}) exceeds max depth ({}).",
            segs.len(),
            m.max_depth
        ));
        return;
    }
    if segs.iter().any(|seg| seg.starts_with('.')) {
        m.error = Some("Category folders cannot start with a dot.".to_string());
        return;
    }

    let (Some(backend), Some(handle)) = (s.backend.clone(), s.app_handle.clone()) else {
        return;
    };
    let storage = m.storage.clone();
    m.is_submitting = true;
    m.error = None;
    spawn_async(async move {
        let res = backend.create_category(storage.clone(), full.clone()).await;
        handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| match res {
            Ok(()) => {
                s.close_modal();
                s.show_toast(format!("Created category '{full}'"), false, tx);
                s.trigger_storages_fetch(tx);
                s.trigger_torrents_fetch(tx);
            }
            Err(err) => {
                if let ActiveModal::CreateCategory(ref mut m) = s.modal {
                    m.is_submitting = false;
                    m.error = Some(err);
                }
            }
        });
    });
}

fn delete_category_dialog(s: &HydroxyUiState, m: &DeleteCategoryModalState) -> El {
    let t = &s.theme;
    let desc = format!(
        "Deleting \"{}/{}\" will remove {} active torrent(s) inside this category and any nested subcategories.",
        m.storage, m.category, m.torrent_count
    );
    let mut box_el = dialog_shell("modal-del-cat", 420.0, 420.0, t)
        .child(dialog_header("Delete Category", t))
        .child(error_banner(&desc, t));
    if let Some(ref err) = m.error {
        box_el = box_el.child(error_banner(err, t));
    }
    box_el
        .child(
            row()
                .key("del-cat-files")
                .w_full()
                .gap(8.0)
                .items_center()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut HydroxyUiState| {
                    if let ActiveModal::DeleteCategory(ref mut m) = s.modal {
                        m.delete_files = !m.delete_files;
                    }
                })
                .child(
                    text(if m.delete_files { "☑" } else { "☐" })
                        .font(FONT_MD)
                        .color(c(t.accent_red)),
                )
                .child(
                    text("Also delete downloaded folder & files from disk")
                        .font(FONT_SM)
                        .color(c(if m.delete_files {
                            t.accent_red
                        } else {
                            t.table_primary_text
                        }))
                        .grow(1.0)
                        .wrap(),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(secondary_button(
                    "del-cat-cancel",
                    "Cancel",
                    t,
                    |s: &mut HydroxyUiState, _| s.close_modal(),
                ))
                .child(danger_button(
                    "del-cat-confirm",
                    if m.is_submitting {
                        "Deleting…"
                    } else {
                        "Delete Category"
                    },
                    m.is_submitting,
                    t,
                    |s: &mut HydroxyUiState, tx: &mut Tx| s.confirm_delete_category(tx),
                )),
        )
}

// =============================================================================
// 5. Log Viewer Modal (Major Disk + Minor Live Stream)
// =============================================================================

fn log_viewer_dialog(s: &HydroxyUiState, m: &LogViewerModalState) -> El {
    let t = &s.theme;
    let lines = match m.category {
        LogCategory::Major => &m.major_lines,
        LogCategory::Minor => &m.minor_lines,
    };
    let q = m.search_edit.text.trim().to_ascii_lowercase();
    let filtered: Vec<_> = lines
        .iter()
        .filter(|l| m.level_filter == LogLevel::All || l.level == m.level_filter)
        .filter(|l| q.is_empty() || l.text.to_ascii_lowercase().contains(&q))
        .collect();

    let err_cnt = lines.iter().filter(|l| l.level == LogLevel::Error).count();
    let warn_cnt = lines.iter().filter(|l| l.level == LogLevel::Warn).count();
    let info_cnt = lines.iter().filter(|l| l.level == LogLevel::Info).count();

    let mut box_el = col()
        .key("modal-log-viewer")
        .w(860.0)
        .max_w_full()
        .h(600.0)
        .max_h_full()
        .padding(14.0)
        .gap(10.0)
        .radius(12.0)
        .fill(c(t.scaffold_bg))
        .border(1.0, c(t.popup_border))
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(text("Logs").font(FONT_LG).color(c(t.title_bar_text)))
                        .child(mode_pill(
                            "log-cat-major",
                            "Major (Disk)",
                            m.category == LogCategory::Major,
                            t,
                            |s: &mut HydroxyUiState, tx: &mut Tx| switch_log_category(s, LogCategory::Major, tx),
                        ))
                        .child(mode_pill(
                            "log-cat-minor",
                            "Minor (Live)",
                            m.category == LogCategory::Minor,
                            t,
                            |s: &mut HydroxyUiState, tx: &mut Tx| switch_log_category(s, LogCategory::Minor, tx),
                        )),
                )
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(mini_chip(
                            "log-autoscroll",
                            if m.auto_scroll { "Auto-scroll: ON" } else { "Auto-scroll: OFF" },
                            t,
                            |s: &mut HydroxyUiState, _| {
                                if let ActiveModal::LogViewer(ref mut lv) = s.modal {
                                    lv.auto_scroll = !lv.auto_scroll;
                                }
                            },
                        ))
                        .child(mini_chip("log-copy-all", "Copy All", t, |s: &mut HydroxyUiState, tx: &mut Tx| {
                            let raw = match &s.modal {
                                ActiveModal::LogViewer(lv) => match lv.category {
                                    LogCategory::Major => lv.raw_major.clone(),
                                    LogCategory::Minor => lv
                                        .minor_lines
                                        .iter()
                                        .map(|l| l.text.as_str())
                                        .collect::<Vec<_>>()
                                        .join("\n"),
                                },
                                _ => String::new(),
                            };
                            tx.copy(raw);
                            s.show_toast("Logs copied to clipboard", false, tx);
                        }))
                        .child(mini_chip("log-close", "Close", t, |s: &mut HydroxyUiState, _| {
                            s.close_modal();
                        })),
                ),
        );

    // Search + Level filter row
    let filters = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(
            text_input(&m.search_edit, FONT_SM)
                .key("log-search-input")
                .label("Filter logs")
                .placeholder("Filter log lines…", c(t.search_bar_hint))
                .color(c(t.search_bar_text))
                .single_line()
                .align_y(rune::Align::Center)
                .w(240.0)
                .h(28.0)
                .px(8.0)
                .radius(5.0)
                .clip_rounded(5.0)
                .fill(c(t.search_bar_bg))
                .border(1.0, c(t.search_bar_border))
                .on_edit_opt(|s: &mut HydroxyUiState| match &mut s.modal {
                    ActiveModal::LogViewer(lv) => Some(&mut lv.search_edit),
                    _ => None,
                }),
        )
        .child(level_chip(format!("All ({})", lines.len()), LogLevel::All, m.level_filter, t.accent_blue, t))
        .child(level_chip(format!("Error ({err_cnt})"), LogLevel::Error, m.level_filter, t.accent_red, t))
        .child(level_chip(format!("Warn ({warn_cnt})"), LogLevel::Warn, m.level_filter, t.accent_amber, t))
        .child(level_chip(format!("Info ({info_cnt})"), LogLevel::Info, m.level_filter, t.accent_green, t));

    box_el = box_el.child(filters).child(h_divider(t));

    let mut log_rows = col().w_full().gap(2.0).padding(8.0);
    if m.is_loading && filtered.is_empty() {
        log_rows = log_rows.child(
            text("Loading logs…")
                .font(FONT_MONO)
                .color(c(t.table_secondary_text)),
        );
    } else if filtered.is_empty() {
        log_rows = log_rows.child(
            text("No matching log lines.")
                .font(FONT_MONO)
                .color(c(t.table_secondary_text)),
        );
    } else {
        for line in filtered {
            let line_color = match line.level {
                LogLevel::Error => t.accent_red,
                LogLevel::Warn => t.accent_amber,
                LogLevel::Info => t.table_primary_text,
                LogLevel::Debug => t.accent_blue,
                LogLevel::Trace => t.table_secondary_text,
                _ => t.table_primary_text,
            };
            log_rows = log_rows.child(
                row()
                    .key(format!("log-ln-{}", line.number))
                    .w_full()
                    .gap(8.0)
                    .child(
                        text(format!("{:>4} |", line.number))
                            .font(FONT_MONO_SM)
                            .color(c(t.table_secondary_text))
                            .w(46.0),
                    )
                    .child(
                        text(line.text.clone())
                            .font(FONT_MONO_SM)
                            .color(c(line_color))
                            .grow(1.0)
                            .wrap(),
                    ),
            );
        }
    }

    box_el.child(
        col()
            .key("log-viewer-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .radius(6.0)
            .fill(c(t.details_content_bg))
            .border(1.0, c(t.divider))
            .scroll(ScrollSpec {
                stick_bottom: m.auto_scroll,
            })
            .child(log_rows),
    )
}

fn switch_log_category(s: &mut HydroxyUiState, next: LogCategory, tx: &mut Tx) {
    let ActiveModal::LogViewer(ref mut lv) = s.modal else {
        return;
    };
    if lv.category == next {
        return;
    }
    let old = lv.category;
    let sub_id = lv.sub_id.clone();
    lv.category = next;
    if old == LogCategory::Minor {
        lv.minor_lines.clear();
        lv.next_minor_num = 1;
        if let Some(backend) = s.backend.clone() {
            spawn_async(async move {
                backend.unsubscribe_minor_logs(sub_id).await;
            });
        }
    }
    s.trigger_log_fetch(tx);
}

fn level_chip(
    label: String,
    level: LogLevel,
    current: LogLevel,
    accent: hydroxy_ui_core::Rgba,
    t: &HydroxyTheme,
) -> El {
    let active = level == current;
    row()
        .key(format!("log-lvl-{:?}", level))
        .h(26.0)
        .px(8.0)
        .items_center()
        .radius(5.0)
        .fill(c(if active {
            accent.with_alpha(44)
        } else {
            t.data_card_bg
        }))
        .border(1.0, c(if active { accent } else { t.divider }))
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut HydroxyUiState| {
            if let ActiveModal::LogViewer(ref mut lv) = s.modal {
                lv.level_filter = level;
            }
        })
        .child(
            text(label)
                .font(FONT_XS_BOLD)
                .color(c(if active { accent } else { t.table_secondary_text })),
        )
}

// =============================================================================
// 6. About & Update Checker Dialog
// =============================================================================

fn about_dialog(s: &HydroxyUiState, m: &AboutModalState) -> El {
    let t = &s.theme;
    let mut box_el = dialog_shell("modal-about", 430.0, 560.0, t)
        .items_center()
        .child(logo_view(s.logo.as_ref(), 58.0, 14.0, t))
        .child(
            text(s.meta.app_title.clone())
                .font(FONT_LG)
                .color(c(t.table_primary_text)),
        )
        .child(
            text(format!("{} • v{} (Rune UI)", s.meta.app_subtitle, s.meta.app_version))
                .font(FONT_XS)
                .color(c(t.table_secondary_text)),
        );

    if let Some(ref res) = m.update_result {
        let banner_text = if res.is_update_available {
            format!(
                "Update available: {} (current: v{})",
                res.latest_version, res.current_version
            )
        } else {
            format!("You are up to date (v{})", res.current_version)
        };
        box_el = box_el.child(
            el().w_full()
                .padding(10.0)
                .radius(6.0)
                .fill(c(if res.is_update_available {
                    t.badge_info_bg
                } else {
                    t.badge_success_bg
                }))
                .child(
                    text(banner_text)
                        .font(FONT_SM_SEMI)
                        .color(c(if res.is_update_available {
                            t.badge_info_text
                        } else {
                            t.badge_success_text
                        })),
                ),
        );
    } else if let Some(ref err) = m.update_error {
        box_el = box_el.child(error_banner(err, t));
    }

    box_el = box_el
        .child(about_link_row(
            "about-check-updates",
            if m.is_checking_updates {
                "Checking for updates…"
            } else {
                "Check for Updates"
            },
            "GitLab & GitHub Releases",
            t,
            |s: &mut HydroxyUiState, _tx: &mut Tx| {
                let Some(handle) = s.app_handle.clone() else {
                    return;
                };
                let cur = s.meta.app_version.clone();
                if let ActiveModal::About(ref mut a) = s.modal {
                    a.is_checking_updates = true;
                    a.update_error = None;
                }
                spawn_async(async move {
                    let res = check_for_updates(&cur).await;
                    handle.update(move |s: &mut HydroxyUiState, _| {
                        if let ActiveModal::About(ref mut a) = s.modal {
                            a.is_checking_updates = false;
                            match res {
                                Ok(r) => a.update_result = Some(r),
                                Err(e) => a.update_error = Some(e),
                            }
                        }
                    });
                });
            },
        ))
        .child(about_link_row(
            "about-gitlab",
            "Source Code (GitLab)",
            "gitlab.com/ForTheCommunity/Hydroxy_Torrent",
            t,
            |s: &mut HydroxyUiState, tx: &mut Tx| open_external_url(s, HYDROXY_GITLAB_RELEASES_URL, tx),
        ))
        .child(about_link_row(
            "about-github",
            "Mirror & Releases (GitHub)",
            "github.com/ForTheCommunity/Hydroxy_Torrent",
            t,
            |s: &mut HydroxyUiState, tx: &mut Tx| open_external_url(s, HYDROXY_GITHUB_RELEASES_URL, tx),
        ))
        .child(about_link_row(
            "about-matrix",
            "Matrix Chat Room",
            "#HydroxyTorrent:matrix.org",
            t,
            |s: &mut HydroxyUiState, tx: &mut Tx| open_external_url(s, HYDROXY_MATRIX_URL, tx),
        ))
        .child(
            text("License: Unlicense (Public Domain) • UI powered by Rune (MIT)")
                .font(FONT_XS)
                .color(c(t.table_secondary_text)),
        )
        .child(secondary_button("about-close", "Close", t, |s: &mut HydroxyUiState, _| {
            s.close_modal();
        }));

    box_el
}

fn about_link_row(
    key: &str,
    title: &str,
    subtitle: &str,
    t: &HydroxyTheme,
    on_press: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .w_full()
        .padding(10.0)
        .justify_between()
        .items_center()
        .radius(8.0)
        .fill(c(t.data_card_bg))
        .hover_fill(c(t.popup_hover))
        .border(1.0, c(t.divider))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(
            col()
                .gap(2.0)
                .child(text(title).font(FONT_SM_SEMI).color(c(t.table_primary_text)))
                .child(text(subtitle).font(FONT_XS).color(c(t.table_secondary_text))),
        )
        .child(text("↗").font(FONT_MD).color(c(t.accent_blue)))
}

fn open_external_url(s: &mut HydroxyUiState, url: &str, tx: &mut Tx) {
    if tx.open_url(url).is_err() {
        tx.copy(url.to_string());
        s.show_toast(format!("Copied URL: {url}"), false, tx);
    }
}

// =============================================================================
// 7. Shutdown Confirmation Dialog
// =============================================================================

fn shutdown_confirm_dialog(s: &HydroxyUiState) -> El {
    let t = &s.theme;
    dialog_shell("modal-shutdown", 400.0, 260.0, t)
        .child(dialog_header(&s.meta.shutdown_dialog_title, t))
        .child(
            text(s.meta.shutdown_dialog_message.clone())
                .font(FONT_SM)
                .color(c(t.table_secondary_text))
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(secondary_button(
                    "shutdown-cancel",
                    "Cancel",
                    t,
                    |s: &mut HydroxyUiState, _| s.close_modal(),
                ))
                .child(
                    row()
                        .key("shutdown-confirm")
                        .h(34.0)
                        .px(16.0)
                        .center()
                        .radius(7.0)
                        .fill(c(t.accent_red))
                        .cursor(Cursor::Pointer)
                        .on_press(|s: &mut HydroxyUiState, tx: &mut Tx| {
                            let is_rc = s.rc_auth.is_some();
                            let Some(backend) = s.backend.clone() else {
                                tx.quit();
                                return;
                            };
                            let Some(handle) = s.app_handle.clone() else {
                                tx.quit();
                                return;
                            };
                            s.close_modal();
                            spawn_async(async move {
                                let _ = backend.shutdown().await;
                                handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                                    if is_rc {
                                        s.return_to_rc_auth(Some(
                                            "Daemon has been shut down.".to_string(),
                                        ));
                                    } else {
                                        tx.quit();
                                    }
                                });
                            });
                        })
                        .child(
                            text(s.meta.shutdown_label.clone())
                                .font(FONT_MD_SEMI)
                                .color(rune::Color {
                                    r: 1.0,
                                    g: 1.0,
                                    b: 1.0,
                                    a: 1.0,
                                }),
                        ),
                ),
        )
}

fn mode_pill(
    key: &str,
    label: &str,
    active: bool,
    t: &HydroxyTheme,
    on_press: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .h(28.0)
        .px(12.0)
        .center()
        .radius(6.0)
        .fill(c(if active {
            t.sidebar_selected_badge_bg
        } else {
            t.data_card_bg
        }))
        .border(1.0, c(if active { t.accent_green } else { t.divider }))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(
            text(label)
                .font(FONT_XS_BOLD)
                .color(c(if active {
                    t.accent_green
                } else {
                    t.table_primary_text
                })),
        )
}

fn mini_chip(
    key: &str,
    label: &str,
    t: &HydroxyTheme,
    on_press: impl Fn(&mut HydroxyUiState, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .h(24.0)
        .px(8.0)
        .center()
        .radius(5.0)
        .fill(c(t.data_card_bg))
        .hover_fill(c(t.popup_hover))
        .border(1.0, c(t.divider))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(text(label).font(FONT_XS_BOLD).color(c(t.table_primary_text)))
}

pub fn open_about_modal(s: &mut HydroxyUiState) {
    s.modal = ActiveModal::About(AboutModalState {
        is_checking_updates: false,
        update_result: None,
        update_error: None,
    });
}
