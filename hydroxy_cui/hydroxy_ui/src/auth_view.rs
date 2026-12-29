use std::sync::Arc;

use hydroxy_ui_core::{
    HttpDaemonBackend, HydroxyBackend, SavedAccount, ServerPingStatus, SessionStorage,
};
use rune::{
    Cursor, El, ScrollSpec, SecretInput, TextEdit, Tx, col, el, row, secret_input, text,
    text_input,
};

use crate::state::{HydroxyUiState, RcAuthState, spawn_async};
use crate::style::{
    FONT_MD, FONT_SM, FONT_SM_SEMI, FONT_XL, FONT_XS, FONT_XS_BOLD, c, c_alpha,
    logo_view, primary_button, secondary_button,
};

pub fn rc_auth_view(s: &HydroxyUiState, rc: &RcAuthState, safe_area: [f32; 4]) -> El {
    let t = &s.theme;
    let [top, right, bottom, left] = safe_area;

    if rc.is_checking_session {
        return col()
            .w_full()
            .h_full()
            .center()
            .gap(12.0)
            .fill(c(t.scaffold_bg))
            .child(logo_view(s.logo.as_ref(), 60.0, 14.0, t))
            .child(
                text("Connecting to HydroxyTorrent daemon…")
                    .font(FONT_MD)
                    .color(c(t.auth_subtitle_text)),
            );
    }

    let mut card = col()
        .key("rc-auth-card")
        .w(400.0)
        .max_w_full()
        .padding(24.0)
        .gap(14.0)
        .radius(14.0)
        .fill(c(t.auth_card_bg))
        .border(1.0, c(t.auth_card_border))
        .child(
            col()
                .w_full()
                .items_center()
                .gap(6.0)
                .child(logo_view(s.logo.as_ref(), 56.0, 14.0, t))
                .child(
                    text(if rc.is_web {
                        "Hydroxy Web-UI Login"
                    } else {
                        "Hydroxy RC"
                    })
                    .font(FONT_XL)
                    .color(c(t.auth_title_text)),
                )
                .child(
                    text(if rc.is_web {
                        "Sign in to manage your torrents"
                    } else {
                        "Connect to a HydroxyTorrent daemon"
                    })
                    .font(FONT_SM)
                    .color(c(t.auth_subtitle_text)),
                ),
        );

    if let Some(ref msg) = rc.status_message {
        card = card.child(
            col()
                .w_full()
                .padding(10.0)
                .radius(8.0)
                .fill(c(t.badge_warning_bg))
                .border(1.0, c_alpha(t.accent_amber, 0.5))
                .child(text(msg.clone()).font(FONT_SM).color(c(t.accent_amber)).w_full().wrap_anywhere()),
        );
    }

    if let Some(ref err) = rc.error_message {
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

    if !rc.is_web && !rc.show_manual_form && !rc.accounts_store.accounts.is_empty() {
        card = card.child(saved_accounts_list(s, rc));
    } else {
        card = card.child(manual_login_form(s, rc));
    }

    col()
        .key("rc-auth-screen")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .fill(c(t.scaffold_bg))
        .scroll(ScrollSpec { stick_bottom: false })
        .child(el().w_full().grow(1.0).padding(20.0).center().child(card))
}

fn saved_accounts_list(s: &HydroxyUiState, rc: &RcAuthState) -> El {
    let t = &s.theme;
    let mut list = col().w_full().gap(8.0);
    for acc in &rc.accounts_store.accounts {
        let status = rc.account_statuses.get(&acc.id).copied();
        let (dot_color, status_text) = match status {
            Some(ServerPingStatus::Authenticated) => (t.accent_green, "Online"),
            Some(ServerPingStatus::Unauthenticated) => (t.accent_amber, "Sign in required"),
            Some(ServerPingStatus::Unreachable) => (t.accent_red, "Offline"),
            None => (t.table_secondary_text, "Checking…"),
        };
        let acc_connect = acc.clone();
        let acc_remove_id = acc.id.clone();
        let connecting = rc.connecting_account_id.as_deref() == Some(acc.id.as_str());

        list = list.child(
            row()
                .key(format!("rc-acc-{}", acc.id))
                .w_full()
                .padding(10.0)
                .gap(8.0)
                .items_center()
                .radius(8.0)
                .fill(c(t.data_card_bg))
                .hover_fill(c(t.popup_hover))
                .border(1.0, c(t.divider))
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut HydroxyUiState, tx: &mut Tx| {
                    connect_saved_account(s, acc_connect.clone(), tx);
                })
                .child(el().size(8.0, 8.0).radius(4.0).fill(c(dot_color)))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .gap(2.0)
                        .child(
                            text(acc.display_label())
                                .font(FONT_SM_SEMI)
                                .color(c(t.table_primary_text))
                                .truncate(),
                        )
                        .child(
                            text(format!(
                                "{} • {} ({})",
                                acc.username,
                                acc.server_host_url,
                                if connecting { "Connecting…" } else { status_text }
                            ))
                            .font(FONT_XS)
                            .color(c(t.table_secondary_text))
                            .truncate(),
                        ),
                )
                .child(
                    el().key(format!("rc-acc-rm-{}", acc.id))
                        .size(24.0, 24.0)
                        .center()
                        .radius(4.0)
                        .hover_fill(c(t.badge_error_bg))
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut HydroxyUiState| {
                            if let Some(ref mut rc) = s.rc_auth {
                                rc.accounts_store.remove(&acc_remove_id);
                                SessionStorage::save_accounts(&rc.accounts_store);
                                if rc.accounts_store.accounts.is_empty() {
                                    rc.show_manual_form = true;
                                }
                            }
                        })
                        .child(text("×").font(FONT_MD).color(c(t.accent_red))),
                ),
        );
    }

    list.child(primary_button(
        "rc-add-account",
        "+ Add Server Account",
        t,
        false,
        |s: &mut HydroxyUiState, _| {
            if let Some(ref mut rc) = s.rc_auth {
                rc.show_manual_form = true;
                rc.label_edit = TextEdit::new("");
                rc.host_edit = TextEdit::new("http://127.0.0.1:10000");
                rc.username_edit = TextEdit::new("");
                rc.password_edit = SecretInput::new("");
                rc.error_message = None;
            }
        },
    ))
}

fn manual_login_form(s: &HydroxyUiState, rc: &RcAuthState) -> El {
    let t = &s.theme;
    let mut form = col().w_full().gap(10.0);

    if !rc.is_web {
        form = form
            .child(auth_field(
                "rc-label",
                "Server Label (optional)",
                "Home Seedbox",
                &rc.label_edit,
                t,
                |s: &mut HydroxyUiState| s.rc_auth.as_mut().map(|r| &mut r.label_edit),
            ))
            .child(auth_field(
                "rc-host",
                "Daemon URL",
                "http://127.0.0.1:10000",
                &rc.host_edit,
                t,
                |s: &mut HydroxyUiState| s.rc_auth.as_mut().map(|r| &mut r.host_edit),
            ));
    }

    form = form
        .child(auth_field(
            "rc-user",
            "Username",
            "admin",
            &rc.username_edit,
            t,
            |s: &mut HydroxyUiState| s.rc_auth.as_mut().map(|r| &mut r.username_edit),
        ))
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(text("Password").font(FONT_XS_BOLD).color(c(t.data_label_text)))
                .child(
                    secret_input(&rc.password_edit, FONT_MD)
                        .key("rc-pass")
                        .label("Password")
                        .placeholder("••••••••", c(t.auth_input_hint))
                        .color(c(t.auth_input_text))
                        .single_line()
                        .align_y(rune::Align::Center)
                        .w_full()
                        .h(36.0)
                        .px(10.0)
                        .radius(7.0)
                        .clip_rounded(7.0)
                        .fill(c(t.auth_input_bg))
                        .border(1.0, c(t.auth_input_border))
                        .on_secret_edit_opt(|s: &mut HydroxyUiState| {
                            s.rc_auth.as_mut().map(|r| &mut r.password_edit)
                        })
                        .on_submit(|s: &mut HydroxyUiState, tx: &mut Tx| submit_rc_login(s, tx)),
                ),
        );
    let mut actions = row().w_full().gap(8.0);
    if !rc.is_web && !rc.accounts_store.accounts.is_empty() {
        actions = actions.child(secondary_button(
            "rc-back-accounts",
            "Back",
            t,
            |s: &mut HydroxyUiState, _| {
                if let Some(ref mut rc) = s.rc_auth {
                    rc.show_manual_form = false;
                    rc.error_message = None;
                }
            },
        ));
    }
    actions = actions.child(
        primary_button(
            "rc-login-submit",
            if rc.is_submitting {
                "Signing in…"
            } else {
                "Sign In"
            },
            t,
            rc.is_submitting,
            |s: &mut HydroxyUiState, tx: &mut Tx| submit_rc_login(s, tx),
        )
        .grow(1.0),
    );

    form.child(actions)
}

fn auth_field(
    key: &str,
    label: &str,
    placeholder: &str,
    edit: &TextEdit,
    t: &hydroxy_ui_core::HydroxyTheme,
    lens: impl for<'a> Fn(&'a mut HydroxyUiState) -> Option<&'a mut TextEdit> + 'static,
) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(text(label).font(FONT_XS_BOLD).color(c(t.data_label_text)))
        .child(
            text_input(edit, FONT_MD)
                .key(key)
                .label(label)
                .placeholder(placeholder, c(t.auth_input_hint))
                .color(c(t.auth_input_text))
                .single_line()
                .align_y(rune::Align::Center)
                .w_full()
                .h(36.0)
                .px(10.0)
                .radius(7.0)
                .clip_rounded(7.0)
                .fill(c(t.auth_input_bg))
                .border(1.0, c(t.auth_input_border))
                .on_edit_opt(lens),
        )
}

fn submit_rc_login(s: &mut HydroxyUiState, _tx: &mut Tx) {
    let Some(ref mut rc) = s.rc_auth else {
        return;
    };
    if rc.is_submitting {
        return;
    }
    let username = rc.username_edit.text.trim().to_string();
    let password = rc.password_edit.expose_secret(|sec| sec.to_string());
    let host = if rc.is_web {
        rc.client.base_url()
    } else {
        SavedAccount::normalize_host(&rc.host_edit.text)
    };
    let label = rc.label_edit.text.trim().to_string();

    if username.is_empty() || password.is_empty() {
        rc.error_message = Some("Username and password are required.".to_string());
        return;
    }

    let Some(handle) = s.app_handle.clone() else {
        return;
    };
    let client = rc.client.clone();
    let is_web = rc.is_web;
    rc.is_submitting = true;
    rc.error_message = None;

    spawn_async(async move {
        let res = client.login(Some(&host), &username, &password).await;
        handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| match res {
            Ok(true) => {
                if !is_web
                    && let Some(ref mut rc) = s.rc_auth
                {
                    let token = client.token().unwrap_or_default();
                    let acc = SavedAccount {
                        id: SavedAccount::build_id(&host, &username),
                        label,
                        server_host_url: host.clone(),
                        username: username.clone(),
                        auth_token: token,
                    };
                    rc.accounts_store.upsert(acc, true);
                    SessionStorage::save_accounts(&rc.accounts_store);
                    rc.password_edit.clear();
                }
                let backend: Arc<dyn HydroxyBackend> =
                    Arc::new(HttpDaemonBackend::from_client(client));
                s.activate_rc_backend(backend, tx);
            }
            Ok(false) => {
                if let Some(ref mut rc) = s.rc_auth {
                    rc.is_submitting = false;
                    rc.error_message = Some("Invalid username or password.".to_string());
                }
            }
            Err(err) => {
                if let Some(ref mut rc) = s.rc_auth {
                    rc.is_submitting = false;
                    rc.error_message = Some(err);
                }
            }
        });
    });
}

fn connect_saved_account(s: &mut HydroxyUiState, account: SavedAccount, _tx: &mut Tx) {
    let Some(ref mut rc) = s.rc_auth else {
        return;
    };
    if !account.has_token() {
        rc.label_edit = TextEdit::new(account.label);
        rc.host_edit = TextEdit::new(account.server_host_url);
        rc.username_edit = TextEdit::new(account.username);
        rc.password_edit = SecretInput::new("");
        rc.show_manual_form = true;
        return;
    }
    let Some(handle) = s.app_handle.clone() else {
        return;
    };
    let client = rc.client.clone();
    rc.connecting_account_id = Some(account.id.clone());
    rc.error_message = None;

    spawn_async(async move {
        client.restore_session(
            &account.server_host_url,
            &account.auth_token,
            &account.username,
        );
        let ping = client.test_connection().await;
        handle.update(move |s: &mut HydroxyUiState, tx: &mut Tx| {
            if ping.is_authenticated() {
                if let Some(ref mut rc) = s.rc_auth {
                    rc.accounts_store.active_account_id = Some(account.id.clone());
                    SessionStorage::save_accounts(&rc.accounts_store);
                }
                let backend: Arc<dyn HydroxyBackend> =
                    Arc::new(HttpDaemonBackend::from_client(client));
                s.activate_rc_backend(backend, tx);
            } else if let Some(ref mut rc) = s.rc_auth {
                rc.connecting_account_id = None;
                rc.account_statuses.insert(account.id.clone(), ping.status);
                if ping.status == ServerPingStatus::Unauthenticated {
                    rc.accounts_store.clear_token(&account.id, true);
                    SessionStorage::save_accounts(&rc.accounts_store);
                    rc.label_edit = TextEdit::new(account.label);
                    rc.host_edit = TextEdit::new(account.server_host_url);
                    rc.username_edit = TextEdit::new(account.username);
                    rc.show_manual_form = true;
                    rc.error_message = Some("Session expired. Please re-enter password.".to_string());
                } else {
                    rc.error_message = ping.error;
                }
            }
        });
    });
}
