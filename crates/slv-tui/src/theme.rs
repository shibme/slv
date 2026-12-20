//! Theme palette and semantic styles mirroring the Go tview TUI.

use ratatui::style::{Color, Modifier, Style};

pub const BACKGROUND: Color = Color::Indexed(16);
pub const BACKGROUND_DARK: Color = Color::Indexed(232);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub infobar_border: Color,
    pub infobar_title: Color,
    pub info_table_label: Color,
    pub info_table_value: Color,
    pub infobar_ascii_art: Color,

    pub main_content_title: Color,
    pub main_content_border: Color,

    pub primary: Color,
    pub secondary: Color,
    pub accent: Color,
    pub accent_bright: Color,
    pub accent_dim: Color,

    pub background: Color,
    pub background_dark: Color,

    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,

    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub info: Color,

    pub border: Color,
    pub border_dark: Color,

    pub focus: Color,
    pub selection: Color,

    pub table_header: Color,
    pub table_label: Color,
    pub table_value: Color,
    pub table_type: Color,
    pub table_name: Color,
    pub table_email: Color,
    pub table_key: Color,
    pub table_empty: Color,
    pub table_masked: Color,
    pub table_error: Color,

    pub list_selected_text: Color,
    pub list_selected_bg: Color,
    pub list_secondary_text: Color,
    pub list_main_text: Color,
    pub form_label: Color,
    pub form_field_text: Color,
    pub form_border: Color,
    pub form_disabled_text: Color,
    pub form_disabled_bg: Color,
    pub form_disabled_border: Color,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            infobar_border: Color::Rgb(0x5a, 0x2a, 0x35),
            infobar_title: Color::Rgb(0xc9, 0x6a, 0x82),
            info_table_label: Color::Rgb(0xc9, 0x6a, 0x82),
            info_table_value: Color::Indexed(250),
            infobar_ascii_art: Color::Indexed(244),

            main_content_title: Color::Indexed(250),
            main_content_border: Color::Rgb(0x9d, 0x3a, 0x4f),

            primary: Color::Indexed(244),
            secondary: Color::Indexed(240),
            accent: Color::Rgb(0x9d, 0x3a, 0x4f),
            accent_bright: Color::Rgb(0xc9, 0x6a, 0x82),
            accent_dim: Color::Rgb(0x5a, 0x2a, 0x35),

            background: BACKGROUND,
            background_dark: BACKGROUND_DARK,

            text_primary: Color::Indexed(250),
            text_secondary: Color::Indexed(244),
            text_muted: Color::Indexed(238),

            success: Color::Indexed(70),
            warning: Color::Indexed(214),
            error: Color::Indexed(160),
            info: Color::Indexed(75),

            border: Color::Indexed(240),
            border_dark: BACKGROUND_DARK,

            focus: Color::Rgb(0xc9, 0x6a, 0x82),
            selection: Color::Rgb(0x9d, 0x3a, 0x4f),

            table_header: Color::Rgb(0xc9, 0x6a, 0x82),
            table_label: Color::Indexed(244),
            table_value: Color::Indexed(250),
            table_type: Color::Indexed(194),
            table_name: Color::Indexed(195),
            table_email: Color::Indexed(250),
            table_key: Color::Indexed(244),
            table_empty: Color::Indexed(238),
            table_masked: Color::Indexed(180),
            table_error: Color::Indexed(160),

            list_selected_text: Color::Indexed(255),
            list_selected_bg: Color::Rgb(0x9d, 0x3a, 0x4f),
            list_secondary_text: Color::Indexed(244),
            list_main_text: Color::Indexed(250),
            form_label: Color::Indexed(244),
            form_field_text: Color::Indexed(250),
            form_border: Color::Rgb(0x9d, 0x3a, 0x4f),
            form_disabled_text: Color::Indexed(238),
            form_disabled_bg: Color::Indexed(16),
            form_disabled_border: Color::Indexed(238),
        }
    }
}

impl Palette {
    pub fn no_color() -> Self {
        let mut p = Self::default();
        let white = Color::Indexed(255);
        let light = Color::Indexed(250);
        let muted = Color::Indexed(244);
        let dim = Color::Indexed(240);
        p.primary = light;
        p.secondary = muted;
        p.accent = white;
        p.accent_bright = white;
        p.accent_dim = dim;
        p.background = BACKGROUND;
        p.background_dark = BACKGROUND_DARK;
        p.text_primary = white;
        p.text_secondary = light;
        p.text_muted = muted;
        p.success = white;
        p.warning = light;
        p.error = white;
        p.info = light;
        p.border = muted;
        p.focus = white;
        p.selection = muted;
        p.infobar_border = muted;
        p.infobar_title = white;
        p.info_table_label = light;
        p.info_table_value = white;
        p.main_content_title = white;
        p.main_content_border = white;
        p.table_header = white;
        p.table_label = muted;
        p.table_value = white;
        p.table_type = light;
        p.table_name = white;
        p.table_email = white;
        p.table_key = muted;
        p.table_empty = dim;
        p.table_masked = light;
        p.table_error = white;
        p.list_selected_text = BACKGROUND;
        p.list_selected_bg = white;
        p.list_secondary_text = light;
        p.list_main_text = white;
        p.form_label = light;
        p.form_field_text = white;
        p.form_border = muted;
        p.form_disabled_text = dim;
        p.form_disabled_border = dim;
        p
    }

    pub fn high_contrast() -> Self {
        let mut p = Self::default();
        p.background = BACKGROUND;
        p.background_dark = BACKGROUND;
        p.text_primary = Color::Indexed(231);
        p.text_secondary = Color::Indexed(255);
        p.text_muted = Color::Indexed(250);
        p.border = Color::Indexed(250);
        p.border_dark = Color::Indexed(238);
        p.focus = Color::Rgb(0xff, 0x7a, 0x96);
        p.accent = Color::Rgb(0xd4, 0x4a, 0x6a);
        p.accent_bright = Color::Rgb(0xff, 0x7a, 0x96);
        p.accent_dim = Color::Rgb(0x7a, 0x2e, 0x3f);
        p.selection = Color::Rgb(0xb8, 0x3b, 0x58);
        p.success = Color::Indexed(46);
        p.warning = Color::Indexed(226);
        p.error = Color::Indexed(196);
        p.info = Color::Indexed(39);
        p.infobar_border = p.accent_bright;
        p.infobar_title = p.accent_bright;
        p.info_table_label = p.accent_bright;
        p.main_content_border = p.accent_bright;
        p.table_header = p.accent_bright;
        p.table_label = Color::Indexed(255);
        p.table_value = Color::Indexed(231);
        p.table_type = Color::Indexed(121);
        p.table_name = Color::Indexed(122);
        p.table_email = Color::Indexed(231);
        p.table_key = Color::Indexed(255);
        p.table_empty = Color::Indexed(250);
        p.table_masked = Color::Indexed(222);
        p.table_error = p.error;
        p.list_selected_text = BACKGROUND;
        p.list_selected_bg = p.accent_bright;
        p.list_secondary_text = Color::Indexed(255);
        p.list_main_text = Color::Indexed(231);
        p.form_label = Color::Indexed(255);
        p.form_field_text = Color::Indexed(231);
        p.form_border = p.accent_bright;
        p.form_disabled_text = Color::Indexed(246);
        p
    }

    pub fn from_env() -> Self {
        if std::env::var("NO_COLOR")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
        {
            return Self::no_color();
        }
        if std::env::var("SLV_TUI_HIGH_CONTRAST")
            .map(|v| truthy(&v))
            .unwrap_or(false)
        {
            return Self::high_contrast();
        }
        Self::default()
    }

    pub fn no_color_env() -> bool {
        std::env::var("NO_COLOR")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    }
}

pub fn truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

pub fn motion_enabled() -> bool {
    !matches!(
        std::env::var("SLV_TUI_MOTION")
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref(),
        Some("0" | "off" | "false" | "no" | "disable" | "disabled")
    )
}

pub fn fg(color: Color) -> Style {
    Style::default().fg(color)
}

pub fn fg_bold(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

pub fn selected_style(p: &Palette) -> Style {
    Style::default()
        .fg(p.text_primary)
        .bg(p.selection)
        .add_modifier(Modifier::BOLD)
}

pub fn list_selected_style(p: &Palette) -> Style {
    Style::default()
        .fg(p.list_selected_text)
        .bg(p.list_selected_bg)
}

pub fn style_form_palette() -> Palette {
    // Go's theme.StyleForm uses the default palette even under NO_COLOR/high contrast.
    Palette::default()
}

/// Approximate tcell RGB values for the indexed colors used when blending.
fn color_rgb(color: Color) -> Option<(f64, f64, f64)> {
    Some(match color {
        Color::Rgb(r, g, b) => (r as f64, g as f64, b as f64),
        Color::Indexed(16) => (0.0, 0.0, 0.0),
        Color::Indexed(232) => (8.0, 8.0, 8.0),
        Color::Indexed(238) => (68.0, 68.0, 68.0),
        Color::Indexed(240) => (88.0, 88.0, 88.0),
        Color::Indexed(244) => (128.0, 128.0, 128.0),
        Color::Indexed(250) => (188.0, 188.0, 188.0),
        Color::Indexed(255) => (238.0, 238.0, 238.0),
        _ => return None,
    })
}

pub fn blend(a: Color, b: Color, t: f64) -> Color {
    let (Some((ar, ag, ab)), Some((br, bg, bb))) = (color_rgb(a), color_rgb(b)) else {
        return if t < 0.5 { a } else { b };
    };
    let lerp = |x: f64, y: f64| (x * (1.0 - t) + y * t).round().clamp(0.0, 255.0) as u8;
    Color::Rgb(lerp(ar, br), lerp(ag, bg), lerp(ab, bb))
}
