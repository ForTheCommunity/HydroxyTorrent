use rune::{Cursor, El, ScrollSpec, Tx, col, el, row, text};

use crate::state::{AndroidSetupState, HydroxyUiState, WAKE_POLL, spawn_async};
use crate::style::{
    FONT_MD, FONT_MONO_SM, FONT_SM, FONT_SM_SEMI, FONT_XL, FONT_XS, c, c_alpha,
    logo_view, primary_button, secondary_button,
};

pub fn android_setup_view(s: &HydroxyUiState, setup: &AndroidSetupState, safe_area: [f32; 4]) -> El {
    let t = &s.theme;
    let [top, right, bottom, left] = safe_area;

    let mut card = col()
        .key("android-setup-card")
        .w(440.0)
        .max_w_full()
        .padding(22.0)
        .gap(14.0)
        .radius(14.0)
        .fill(c(t.auth_card_bg))
        .border(1.0, c(t.auth_card_border))
        .child(
            col()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(logo_view(s.logo.as_ref(), 54.0, 14.0, t))
                .child(
                    text("Configure Storage Locations")
                        .font(FONT_XL)
                        .color(c(t.table_primary_text)),
                )
                .child(
                    text("Hydroxide stores downloads in Internal Storage and optionally enables your removable SD Card (direct POSIX or Android SAF).")
                        .font(FONT_SM)
                        .color(c(t.table_secondary_text))
                        .wrap(),
                ),
        );

    if let Some(ref warn) = setup.missing_root_warning {
        card = card.child(
            col()
                .w_full()
                .padding(10.0)
                .radius(8.0)
                .fill(c(t.badge_warning_bg))
                .border(1.0, c_alpha(t.accent_amber, 0.5))
                .child(text(warn.clone()).font(FONT_SM).color(c(t.accent_amber)).w_full().wrap_anywhere()),
        );
    }

    if let Some(ref err) = setup.error_message {
        card = card.child(
            col()
                .w_full()
                .padding(10.0)
                .radius(8.0)
                .fill(c(t.badge_error_bg))
                .border(1.0, c_alpha(t.accent_red, 0.5))
                .child(text(err.clone()).font(FONT_SM).color(c(t.accent_red)).w_full().wrap_anywhere()),
        );
    }

    if !setup.has_all_files_access {
        card = card.child(primary_button(
            "android-grant-all-files",
            "Grant All Files Access",
            t,
            setup.is_starting,
            |s: &mut HydroxyUiState, _| {
                let Some(ref setup) = s.android_setup else {
                    return;
                };
                let bridge = setup.bridge.clone();
                let Some(handle) = s.app_handle.clone() else {
                    return;
                };
                spawn_async(async move {
                    let granted = bridge.request_all_files_access();
                    let roots = bridge.get_storage_roots();
                    handle.update(move |s: &mut HydroxyUiState, _| {
                        if let Some(ref mut st) = s.android_setup {
                            st.has_all_files_access = granted;
                            st.roots = roots;
                            if !granted {
                                st.error_message = Some(
                                    "All Files Access was not granted. Enable it in Settings to continue.".to_string(),
                                );
                            } else {
                                st.error_message = None;
                            }
                        }
                    });
                });
            },
        ));
    } else {
        let internal = setup
            .roots
            .internal_root
            .clone()
            .unwrap_or_else(|| "/storage/emulated/0/Hydroxy Torrent".to_string());

        card = card.child(
            col()
                .w_full()
                .padding(12.0)
                .gap(4.0)
                .radius(8.0)
                .fill(c(t.data_card_bg))
                .border(1.0, c(t.accent_green))
                .child(
                    text("Primary: Internal Storage")
                        .font(FONT_SM_SEMI)
                        .color(c(t.accent_green)),
                )
                .child(
                    text(internal)
                        .font(FONT_MONO_SM)
                        .color(c(t.table_primary_text))
                        .wrap(),
                ),
        );

        // External SD Card option (Direct POSIX or SAF picker)
        if setup.roots.sd_card_root_writable
            && let Some(ref sd) = setup.roots.sd_card_root
        {
            card = card.child(
                row()
                    .key("android-sd-direct-toggle")
                    .w_full()
                    .padding(12.0)
                    .gap(8.0)
                    .items_center()
                    .radius(8.0)
                    .fill(c(t.data_card_bg))
                    .border(1.0, c(t.divider))
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut HydroxyUiState| {
                        if let Some(ref mut st) = s.android_setup {
                            st.enable_direct_sd = !st.enable_direct_sd;
                        }
                    })
                    .child(
                        text(if setup.enable_direct_sd { "☑" } else { "☐" })
                            .font(FONT_MD)
                            .color(c(t.accent_green)),
                    )
                    .child(
                        col()
                            .grow(1.0)
                            .gap(2.0)
                            .child(
                                text("Enable External SD Card (Direct POSIX)")
                                    .font(FONT_SM_SEMI)
                                    .color(c(t.table_primary_text)),
                            )
                            .child(
                                text(sd.clone())
                                    .font(FONT_MONO_SM)
                                    .color(c(t.table_secondary_text))
                                    .truncate(),
                            ),
                    ),
            );
        } else {
            let saf_label = setup
                .saf_selection
                .as_ref()
                .map(|sel| format!("Selected SD Folder: {}", sel.display_name))
                .unwrap_or_else(|| "Optional: Pick SD Card Folder via Android SAF".to_string());
            card = card.child(
                col()
                    .w_full()
                    .padding(12.0)
                    .gap(8.0)
                    .radius(8.0)
                    .fill(c(t.data_card_bg))
                    .border(1.0, c(t.divider))
                    .child(
                        text(saf_label)
                            .font(FONT_XS)
                            .color(c(t.table_primary_text))
                            .wrap(),
                    )
                    .child(secondary_button(
                        "android-pick-saf",
                        "Choose SD Card Folder (SAF)…",
                        t,
                        |s: &mut HydroxyUiState, _| {
                            let Some(ref setup) = s.android_setup else {
                                return;
                            };
                            let bridge = setup.bridge.clone();
                            let Some(handle) = s.app_handle.clone() else {
                                return;
                            };
                            spawn_async(async move {
                                let res = bridge.pick_saf_tree();
                                handle.update(move |s: &mut HydroxyUiState, _| {
                                    if let Some(ref mut st) = s.android_setup {
                                        match res {
                                            Ok(Some(sel)) => {
                                                st.saf_selection = Some(sel);
                                                st.error_message = None;
                                            }
                                            Ok(None) => {}
                                            Err(err) => st.error_message = Some(err),
                                        }
                                    }
                                });
                            });
                        },
                    )),
            );
        }

        let can_launch = !setup.is_starting && setup.roots.internal_root.is_some();
        card = card.child(primary_button(
            "android-launch-engine",
            if setup.is_starting {
                "Starting BitTorrent Engine…"
            } else {
                "Continue & Start Hydroxide"
            },
            t,
            !can_launch,
            |s: &mut HydroxyUiState, _| launch_android_engine(s),
        ));
    }

    col()
        .key("android-setup-screen")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .fill(c(t.scaffold_bg))
        .scroll(ScrollSpec { stick_bottom: false })
        .child(el().w_full().grow(1.0).padding(18.0).center().child(card))
}

fn launch_android_engine(s: &mut HydroxyUiState) {
    let Some(ref mut st) = s.android_setup else {
        return;
    };
    let Some(internal_root) = st.roots.internal_root.clone() else {
        return;
    };
    let (external_root, saf_uri) = if st.roots.sd_card_root_writable
        && st.enable_direct_sd
        && st.roots.sd_card_root.is_some()
    {
        (st.roots.sd_card_root.clone(), None)
    } else if let Some(ref sel) = st.saf_selection {
        let lower = sel.display_name.trim_end_matches('/').to_ascii_lowercase();
        let ext = if lower == "hydroxy torrent" || lower.ends_with("/hydroxy torrent") {
            "saf://".to_string()
        } else {
            "saf://Hydroxy Torrent".to_string()
        };
        (Some(ext), Some(sel.tree_uri.clone()))
    } else {
        (None, None)
    };

    let bridge = st.bridge.clone();
    let Some(handle) = s.app_handle.clone() else {
        return;
    };
    st.is_starting = true;
    st.error_message = None;

    spawn_async(async move {
        let res = bridge.launch_engine(internal_root, external_root, saf_uri);
        handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| match res {
            Ok(backend) => {
                s.meta = backend.meta();
                s.caps = backend.capabilities();
                s.connection_state = backend.connection_state();
                s.backend = Some(backend);
                s.android_setup = None;
                s.trigger_poll_all(tx);
                s.drain_incoming_links(tx);
                tx.wake_at_key(WAKE_POLL, tx.clock() + 1.5);
            }
            Err(err) => {
                if let Some(ref mut st) = s.android_setup {
                    st.is_starting = false;
                    st.error_message = Some(err);
                }
            }
        });
    });
}
