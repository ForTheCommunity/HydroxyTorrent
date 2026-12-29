use hydroxy_ui_core::{HydroxyTheme, Rgba};
use rune::{
    Color, Cursor, El, Icon, Pixels, SurfaceFit, SvgRasterOptions, TextStyle, el, row, text,
};

const HYDROXY_TORRENT_SVG: &[u8] = include_bytes!("../../../assets/logo/hydroxy_torrent_logo.svg");
const HYDROXY_RC_SVG: &[u8] = include_bytes!("../../../assets/logo/hydroxy_rc_logo.svg");

pub static POWER_ICON: rune::Icon =
    rune::Icon::svg("power", include_str!("../../../assets/icons/power.svg"));

pub static SWITCH_ICON: rune::Icon = Icon::svg(
    "switch-account",
    include_str!("../../../assets/icons/switch.svg"),
);

pub static LOGOUT_ICON: rune::Icon =
    Icon::svg("logout", include_str!("../../../assets/icons/logout.svg"));

pub fn c(rgba: Rgba) -> Color {
    Color::srgba_u8(rgba.r, rgba.g, rgba.b, rgba.a)
}

pub fn c_alpha(rgba: Rgba, alpha: f32) -> Color {
    Color::srgb_u8(rgba.r, rgba.g, rgba.b).alpha(alpha)
}

pub const FONT_XS: TextStyle = TextStyle::new(10.5, 400.0);
pub const FONT_XS_BOLD: TextStyle = TextStyle::new(10.5, 700.0);
pub const FONT_SM: TextStyle = TextStyle::new(11.5, 400.0);
pub const FONT_SM_SEMI: TextStyle = TextStyle::new(11.5, 600.0);
pub const FONT_MD: TextStyle = TextStyle::new(12.5, 400.0);
pub const FONT_MD_SEMI: TextStyle = TextStyle::new(12.5, 600.0);
pub const FONT_LG: TextStyle = TextStyle::new(15.0, 700.0);
pub const FONT_XL: TextStyle = TextStyle::new(20.0, 700.0);
pub const FONT_MONO: TextStyle = TextStyle::new(11.5, 400.0).mono();
pub const FONT_MONO_SM: TextStyle = TextStyle::new(10.5, 400.0).mono();

pub fn load_app_logo(use_remote_logo: bool) -> Option<Pixels> {
    let svg = if use_remote_logo {
        HYDROXY_RC_SVG
    } else {
        HYDROXY_TORRENT_SVG
    };
    let opts = SvgRasterOptions::new(128);
    let (w, h, rgba) = rune::svg_rgba_with_options(svg, &opts).ok()?;
    Some(Pixels::from_rgba(w, h, rgba))
}

pub fn logo_view(logo: Option<&Pixels>, size: f32, radius: f32, t: &HydroxyTheme) -> El {
    if let Some(px) = logo {
        el().size(size, size)
            .radius(radius)
            .clip_rounded(radius)
            .pixels_fit(px, SurfaceFit::Fit)
    } else {
        el().size(size, size)
            .radius(radius)
            .fill(c(t.title_bar_logo))
            .center()
            .child(
                text("H")
                    .font(TextStyle::new(size * 0.55, 800.0))
                    .color(c(t.auth_button_text)),
            )
    }
}

pub fn status_badge(status: &str, t: &HydroxyTheme) -> El {
    let lower = status.to_ascii_lowercase();
    let (bg, fg) = match lower.as_str() {
        "downloading" | "seeding" | "completed" => (t.badge_success_bg, t.badge_success_text),
        "paused" | "stopped" | "stalled" | "queued" | "checking" => {
            (t.badge_warning_bg, t.badge_warning_text)
        }
        "error" | "failed" => (t.badge_error_bg, t.badge_error_text),
        _ => (t.badge_info_bg, t.badge_info_text),
    };
    let label = capitalize_status(&lower);
    row()
        .h(20.0)
        .px(7.0)
        .items_center()
        .radius(4.0)
        .fill(c(bg))
        .child(text(label).font(FONT_XS_BOLD).color(c(fg)))
}

pub fn capitalize_status(raw: &str) -> String {
    match raw {
        "fetching_metadata" => "Metadata".to_string(),
        "" => "Unknown".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => "Unknown".to_string(),
            }
        }
    }
}

pub fn toolbar_button<S: 'static>(
    key: impl Into<String>,
    label: impl Into<String>,
    t: &HydroxyTheme,
    accent: Option<Rgba>,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let fg = accent.unwrap_or(t.title_bar_text);
    row()
        .key(key.into())
        .h(28.0)
        .px(9.0)
        .items_center()
        .gap(5.0)
        .radius(5.0)
        .fill(c(t.data_card_bg))
        .hover_fill(c(t.popup_hover))
        .border(1.0, c(t.divider))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(text(label.into()).font(FONT_SM_SEMI).color(c(fg)))
}

pub fn primary_button<S: 'static>(
    key: impl Into<String>,
    label: impl Into<String>,
    t: &HydroxyTheme,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let mut btn = row()
        .key(key.into())
        .h(34.0)
        .px(16.0)
        .center()
        .radius(7.0)
        .fill(if disabled {
            c_alpha(t.auth_button_bg, 0.45)
        } else {
            c(t.auth_button_bg)
        })
        .hover_fill(c(t.auth_button_hover))
        .cursor(if disabled {
            Cursor::NotAllowed
        } else {
            Cursor::Pointer
        })
        .disabled(disabled)
        .child(
            text(label.into())
                .font(FONT_MD_SEMI)
                .color(c(t.auth_button_text)),
        );
    if !disabled {
        btn = btn.on_press(on_press);
    }
    btn
}

pub fn secondary_button<S: 'static>(
    key: impl Into<String>,
    label: impl Into<String>,
    t: &HydroxyTheme,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    row()
        .key(key.into())
        .h(34.0)
        .px(14.0)
        .center()
        .radius(7.0)
        .fill(c(t.data_card_bg))
        .hover_fill(c(t.popup_hover))
        .border(1.0, c(t.divider))
        .cursor(Cursor::Pointer)
        .on_press(on_press)
        .child(
            text(label.into())
                .font(FONT_MD_SEMI)
                .color(c(t.table_primary_text)),
        )
}

pub fn h_divider(t: &HydroxyTheme) -> El {
    el().w_full().h(1.0).fill(c(t.divider))
}

pub fn v_divider(t: &HydroxyTheme) -> El {
    el().w(1.0).h_full().fill(c(t.divider))
}
