//! Rendering for all TUI pages, shared components, and overlays.

use crate::app::{
    App, CONCEALED, EnvFocus, EnvView, FieldKind, FormField, FormModal, HELP_TEXT, NewEnvWizard,
    Overlay, Page, env_value,
};
use crate::logo::{ART, Grid};
use crate::theme::{self, Palette, blend, fg, list_selected_style};
use crate::widgets::{
    Align, ListRenderState, ListRow, PanelStyle, TableCell, TableSpec, draw_list, draw_list_plain,
    draw_panel, draw_table, fill, inner, put, put_aligned, wrap_text,
};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use slv_core::config;
use slv_core::environments::{Environment, USER};
use slv_core::envproviders;
use unicode_width::UnicodeWidthStr;

pub(crate) fn format_built_at(timestamp: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%d %b %Y %I:%M:%S %p %Z")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    if app.show_splash {
        draw_splash(frame.buffer_mut(), area, app);
        return;
    }
    let palette = &app.palette;
    fill(
        frame.buffer_mut(),
        area,
        Style::default().bg(palette.background),
    );
    if area.height < 16 || area.width < 40 {
        put(
            frame.buffer_mut(),
            area.x,
            area.y,
            area.width,
            "Terminal too small for SLV TUI",
            fg(palette.error),
        );
        return;
    }
    let info_height = 8u16;
    let status_height = 4u16;
    let content_y = area.y + info_height;
    let content_height = area.height.saturating_sub(info_height + status_height);
    draw_info_bar(
        frame.buffer_mut(),
        Rect::new(area.x, area.y, area.width, info_height),
        app,
    );
    let content_area = Rect::new(area.x, content_y, area.width, content_height);
    draw_page_frame(frame.buffer_mut(), content_area, app);
    draw_status_bar(
        frame.buffer_mut(),
        Rect::new(
            area.x,
            area.y + area.height.saturating_sub(status_height),
            area.width,
            status_height,
        ),
        app,
    );
    if app.overlay.is_some() {
        let modal_area = Rect::new(area.x, content_y, area.width, content_height);
        draw_overlay(frame.buffer_mut(), modal_area, area, app);
    }
}

fn draw_splash(buf: &mut Buffer, area: Rect, app: &App) {
    let palette = &app.palette;
    fill(buf, area, Style::default().bg(palette.background));
    draw_panel(
        buf,
        area,
        PanelStyle {
            title: "",
            focused: true,
            border: palette.accent,
            title_color: palette.accent_bright,
            title_align: Align::Center,
            background: palette.background,
        },
    );
    let grid = Grid::parse(ART);
    let elapsed = app.splash_started.elapsed();
    let lines = if app.motion_enabled {
        let frame_idx = (elapsed.as_millis() / 28).min(22) as f64;
        if frame_idx <= 0.0 {
            Vec::new()
        } else if frame_idx >= 22.0 {
            grid.final_lines()
        } else {
            grid.reveal_lines(frame_idx / 22.0)
        }
    } else {
        grid.final_lines()
    };
    let art_h = grid.rows as u16;
    let inner_h = area.height.saturating_sub(2);
    let top_pad = inner_h.saturating_sub(art_h + 3) / 2;
    let logo_top = area.y + 1 + top_pad;
    let x = area.x + area.width.saturating_sub(grid.width as u16) / 2;
    for (idx, line) in lines.iter().enumerate() {
        let y = logo_top + idx as u16;
        if y >= area.y + area.height.saturating_sub(1) {
            break;
        }
        let mut x_pos = x;
        for span in &line.spans {
            let w = put(
                buf,
                x_pos,
                y,
                area.x + area.width - 1 - x_pos,
                &span.content,
                span.style,
            );
            x_pos += w;
        }
    }
    let subtitle = "Secure Local Vault";
    let subtitle_y = logo_top + art_h + 2;
    if subtitle_y < area.y + area.height.saturating_sub(1) {
        put_aligned(
            buf,
            area.x + 1,
            subtitle_y,
            area.width.saturating_sub(2),
            subtitle,
            Align::Center,
            Style::default().fg(palette.accent_bright),
        );
    }
}

fn draw_info_bar(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let border = if app.motion_enabled {
        let elapsed = app.pulse_started.elapsed().as_millis() as f64;
        if elapsed < 240.0 {
            blend(
                p.accent_bright,
                p.infobar_border,
                (elapsed / 240.0).min(1.0),
            )
        } else {
            p.infobar_border
        }
    } else {
        p.infobar_border
    };
    draw_panel(
        buf,
        area,
        PanelStyle {
            title: "Secure Local Vault",
            focused: false,
            border,
            title_color: p.infobar_title,
            title_align: Align::Center,
            background: p.background,
        },
    );
    let inner = inner(area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    // Version table on the right, pinned with width calculated from content.
    let built_at = format_built_at(config::COMMIT_DATE);
    let rust_version_short = config::RUST_VERSION
        .split_whitespace()
        .next()
        .unwrap_or(config::RUST_VERSION)
        .to_string();
    let rows: Vec<(&str, String)> = vec![
        ("SLV Version", config::VERSION_NO_PREFIX.to_string()),
        ("Built At", built_at),
        ("Release", config::RELEASE_URL.to_string()),
        ("Git Commit", config::FULL_COMMIT.to_string()),
        ("Web", config::WEBSITE.to_string()),
        (
            "Platform",
            format!("{}/{}", config::go_os(), config::go_arch()),
        ),
        ("Rust Version", rust_version_short),
    ];
    let mut version_width = 0u16;
    let mut version_label_width = 0u16;
    for (label, value) in &rows {
        let label_w = UnicodeWidthStr::width(*label) as u16;
        version_label_width = version_label_width.max(label_w);
        let width = label_w + 3 + UnicodeWidthStr::width(value.as_str()) as u16;
        version_width = version_width.max(width);
    }
    let version_width = (version_width + 6).min(inner.width);
    let left_width = inner.width.saturating_sub(version_width);
    let profile_name = app
        .active_profile_name()
        .unwrap_or_else(|| "No Profile".to_string());
    let self_env = app.self_environment();
    let left_rows: Vec<(&str, String, Color)> = if let Some(env) = &self_env {
        let public_key = env.public_key.clone();
        vec![
            ("Profile:", profile_name, p.info_table_value),
            ("Environment:", env.name.clone(), p.info_table_value),
            ("Email:", env.email.clone(), p.info_table_value),
            ("Type:", env.env_type.clone(), p.info),
            ("Public Key:", public_key, p.info_table_value),
        ]
    } else {
        vec![
            ("Profile:", profile_name, p.info_table_value),
            (
                "Status:",
                "No self environment is set".to_string(),
                p.warning,
            ),
        ]
    };
    let label_width = left_rows
        .iter()
        .map(|(l, _, _)| UnicodeWidthStr::width(*l) as u16)
        .max()
        .unwrap_or(0)
        + 1;
    for (row, (label, value, color)) in left_rows.iter().enumerate() {
        let y = inner.y + row as u16;
        if y >= inner.y + inner.height {
            break;
        }
        put(
            buf,
            inner.x,
            y,
            left_width.min(label_width),
            label,
            Style::default().fg(p.info_table_label),
        );
        let value_width = left_width.saturating_sub(label_width);
        if value_width > 0 {
            let value_display_width = UnicodeWidthStr::width(value.as_str()) as u16;
            if value_display_width > value_width {
                let truncated =
                    crate::widgets::truncate_to_width(value, value_width.saturating_sub(1));
                let tw = put(
                    buf,
                    inner.x + label_width,
                    y,
                    value_width,
                    &truncated,
                    Style::default().fg(*color),
                );
                put(
                    buf,
                    inner.x + label_width + tw,
                    y,
                    value_width.saturating_sub(tw),
                    "…",
                    Style::default().fg(*color),
                );
            } else {
                put(
                    buf,
                    inner.x + label_width,
                    y,
                    value_width,
                    value,
                    Style::default().fg(*color),
                );
            }
        }
    }
    let vx = inner.x + left_width;
    for (row, (label, value)) in rows.iter().enumerate() {
        let y = inner.y + row as u16;
        if y >= inner.y + inner.height {
            break;
        }
        put(
            buf,
            vx,
            y,
            version_width.saturating_sub(1),
            label,
            Style::default().fg(p.text_secondary),
        );
        let value_x = vx + version_label_width;
        put(
            buf,
            value_x,
            y,
            version_width.saturating_sub(value_x.saturating_sub(vx)),
            &format!(" : {value}"),
            Style::default().fg(p.text_primary),
        );
    }
}

fn colorize_help_spans(text: &str, palette: &Palette) -> Vec<(String, Style)> {
    let accent = Style::default().fg(palette.accent_bright);
    let normal = Style::default().fg(palette.text_primary);
    let dim = Style::default().fg(palette.border);
    let multi_keys = [
        "Shift+Tab",
        "Ctrl+C",
        "Ctrl+E",
        "Ctrl+N",
        "Ctrl+R",
        "Ctrl+S",
        "Ctrl+D",
        "Backspace",
        "Enter",
        "Tab",
        "F1",
        "Esc",
        "↑/↓",
        "↑↓",
        "←",
        "→",
    ];
    let mut spans: Vec<(String, Style)> = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut normal_buf = String::new();
    let flush_normal = |normal_buf: &mut String, spans: &mut Vec<(String, Style)>| {
        if !normal_buf.is_empty() {
            spans.push((std::mem::take(normal_buf), normal));
        }
    };
    while i < bytes.len() {
        if text[i..].starts_with(" | ") {
            flush_normal(&mut normal_buf, &mut spans);
            spans.push((" | ".to_string(), dim));
            i += 3;
            continue;
        }
        let mut matched = false;
        for key in multi_keys {
            if text[i..].starts_with(key) && text[i + key.len()..].starts_with(':') {
                flush_normal(&mut normal_buf, &mut spans);
                spans.push((format!("{key}:"), accent));
                i += key.len() + 1;
                matched = true;
                break;
            }
        }
        if matched {
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        if (i == 0 || bytes[i - 1] == b' ')
            && ch.is_ascii_lowercase()
            && bytes.get(i + 1) == Some(&b':')
        {
            flush_normal(&mut normal_buf, &mut spans);
            spans.push((format!("{ch}:"), accent));
            i += 2;
            continue;
        }
        normal_buf.push(ch);
        i += ch.len_utf8();
    }
    flush_normal(&mut normal_buf, &mut spans);
    spans
}

fn draw_status_bar(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let border = if app.message_at.is_some() && app.motion_enabled {
        let elapsed = app
            .message_at
            .map(|t| t.elapsed().as_millis() as f64)
            .unwrap_or(9999.0);
        if elapsed < 240.0 {
            let highlight = if app.is_error { p.error } else { p.success };
            blend(highlight, p.border, (elapsed / 240.0).min(1.0))
        } else {
            p.border
        }
    } else {
        p.border
    };
    draw_panel(
        buf,
        area,
        PanelStyle {
            title: " Status ",
            focused: false,
            border,
            title_color: p.main_content_title,
            title_align: Align::Left,
            background: p.background,
        },
    );
    let inner = inner(area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let title = app.page_route_name();
    let mut x = inner.x;
    let page_span = format!("Page: {title}");
    let page_w = put(
        buf,
        x,
        inner.y,
        inner.width,
        "Page:",
        Style::default().fg(p.accent_bright),
    );
    x += page_w;
    if inner.width > x.saturating_sub(inner.x) {
        let title_w = put(
            buf,
            x,
            inner.y,
            inner.width.saturating_sub(x.saturating_sub(inner.x)),
            &format!(" {title}"),
            Style::default().fg(p.text_primary),
        );
        x += title_w;
    }
    let _ = page_span;
    if x + 2 < inner.x + inner.width {
        put(
            buf,
            x,
            inner.y,
            inner.width.saturating_sub(x.saturating_sub(inner.x)),
            " | ",
            Style::default().fg(p.border),
        );
        x += 3;
    }
    if !app.message.is_empty() {
        let color = if app.is_error {
            p.error
        } else if is_success_message(&app.message) {
            p.success
        } else {
            p.text_primary
        };
        put(
            buf,
            x,
            inner.y,
            inner.x + inner.width - x,
            &app.message,
            Style::default().fg(color),
        );
    } else {
        let mut spans = Vec::new();
        for (idx, part) in "F1/?: Help | Esc: Back | Ctrl+C: Quit"
            .split(" | ")
            .enumerate()
        {
            if idx > 0 {
                spans.push((" | ".to_string(), Style::default().fg(p.border)));
            }
            if let Some((key, rest)) = part.split_once(": ") {
                spans.push((format!("{key}:"), Style::default().fg(p.accent_bright)));
                spans.push((format!(" {rest}"), Style::default().fg(p.text_primary)));
            } else {
                spans.push((part.to_string(), Style::default().fg(p.text_primary)));
            }
        }
        for (text, style) in spans {
            let w = put(buf, x, inner.y, inner.x + inner.width - x, &text, style);
            x += w;
            if x >= inner.x + inner.width {
                break;
            }
        }
    }
    if inner.height > 1 {
        let help = app.status_help();
        let mut x = inner.x;
        for (text, style) in colorize_help_spans(&help, p) {
            let w = put(buf, x, inner.y + 1, inner.x + inner.width - x, &text, style);
            x += w;
            if x >= inner.x + inner.width {
                break;
            }
        }
    }
}

fn is_success_message(msg: &str) -> bool {
    let lower = msg.to_lowercase();
    [
        "copied",
        "success",
        "created",
        "updated",
        "edited",
        "synced",
        "deleted",
        "refreshed",
        "imported",
        "exported",
        "added",
        "saved",
        "registered",
        "completed",
        "activated",
        "granted",
        "dereferenced",
        "referenced",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

fn draw_page_frame(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let border = if app.motion_enabled {
        let elapsed = app.pulse_started.elapsed().as_millis() as f64;
        if elapsed < 240.0 {
            blend(Color::Indexed(255), p.focus, (elapsed / 240.0).min(1.0))
        } else {
            p.focus
        }
    } else {
        p.focus
    };
    let page_focus = app.overlay.is_none()
        && match app.page {
            Page::Vaults => app.vault_focus == 1,
            Page::VaultEdit | Page::VaultNew => app.vault_form_interacted,
            _ => true,
        };
    let title = app.page_title();
    draw_panel(
        buf,
        area,
        PanelStyle {
            title: &title,
            focused: page_focus,
            border,
            title_color: p.main_content_title,
            title_align: Align::Center,
            background: p.background,
        },
    );
    let content = inner(area);
    if content.width == 0 || content.height == 0 {
        return;
    }
    match app.page {
        Page::Main => draw_main_page(buf, content, app),
        Page::Vaults => draw_vaults_page(buf, content, app),
        Page::VaultView => draw_vault_view_page(buf, content, app),
        Page::VaultEdit | Page::VaultNew => draw_vault_form_page(buf, content, app),
        Page::Profiles => draw_profiles_page(buf, content, app),
        Page::Environments => draw_environments_page(buf, content, app),
        Page::NewEnvironment => draw_new_environment_page(buf, content, app),
        Page::System => draw_system_page(buf, content, app),
        Page::Help => draw_help_page(buf, content, app),
    }
}

fn draw_main_page(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let left_width = 71u16.min(area.width.saturating_sub(20));
    let left_area = Rect::new(area.x, area.y, left_width, area.height);
    let right_area = Rect::new(
        area.x + left_width,
        area.y,
        area.width.saturating_sub(left_width),
        area.height,
    );
    draw_panel(
        buf,
        left_area,
        PanelStyle {
            title: "",
            focused: false,
            border: p.border,
            title_color: p.accent_bright,
            title_align: Align::Center,
            background: p.background,
        },
    );
    let left_inner = inner(left_area);
    let grid = Grid::parse(ART);
    let mut logo_lines = grid.final_lines();
    if app.motion_enabled && app.page == Page::Main {
        let elapsed = app.main_started.elapsed();
        let first_delay = std::time::Duration::from_secs(4);
        let cycle = std::time::Duration::from_millis(9000 + 512);
        if elapsed >= first_delay {
            let into = (elapsed - first_delay).as_millis() as u64 % cycle.as_millis() as u64;
            if into < 512 {
                let frame = into / 32;
                if frame > 0 && frame < 16 {
                    let center = -0.18 + (frame as f64 / 16.0) * 1.36;
                    logo_lines = grid.shimmer_lines(center);
                }
            }
        }
    }
    let art_h = grid.rows as u16;
    let block_h = art_h + 6;
    let top = left_inner.y + left_inner.height.saturating_sub(block_h) / 2;
    let logo_x = left_inner.x + left_inner.width.saturating_sub(grid.width as u16) / 2;
    for (idx, line) in logo_lines.iter().enumerate() {
        let y = top + idx as u16;
        if y >= left_inner.y + left_inner.height {
            break;
        }
        let mut x = logo_x;
        for span in &line.spans {
            let w = put(
                buf,
                x,
                y,
                left_inner.x + left_inner.width - x,
                &span.content,
                span.style,
            );
            x += w;
        }
    }
    let mut row = top + art_h + 2;
    if row < left_inner.y + left_inner.height {
        put_aligned(
            buf,
            left_inner.x,
            row,
            left_inner.width,
            "Secure Local Vault",
            Align::Center,
            Style::default().fg(p.accent_bright),
        );
        row += 2;
    }
    if row < left_inner.y + left_inner.height {
        put_aligned(
            buf,
            left_inner.x,
            row,
            left_inner.width,
            "Made with ❤️  from 🇮🇳  for a secure decentralized future.",
            Align::Center,
            Style::default().fg(Color::Rgb(0x85, 0x8a, 0x8e)),
        );
    }

    draw_panel(
        buf,
        right_area,
        PanelStyle {
            title: "",
            focused: app.overlay.is_none(),
            border: p.border,
            title_color: p.accent_bright,
            title_align: Align::Center,
            background: p.background,
        },
    );
    let ri = inner(right_area);
    if ri.width <= 14 || ri.height == 0 {
        return;
    }
    let list_x = ri.x + 10;
    let list_width = ri.width.saturating_sub(14);
    let list_height = 16u16;
    let list_top = ri.y + ri.height.saturating_sub(list_height) / 2;
    let items = [
        (
            "Vaults",
            "Browse, inspect, edit, share and run vault secrets",
            Some('v'),
        ),
        ("Profiles", "Manage profiles and remote sync", Some('p')),
        (
            "Environments",
            "Manage environments and access keys",
            Some('e'),
        ),
        ("System", "System information and reset", Some('s')),
        ("Help", "Shortcuts and documentation", Some('h')),
    ];
    let mut rows: Vec<ListRow> = items
        .iter()
        .enumerate()
        .map(|(idx, (title, desc, shortcut))| {
            let style = if idx == app.main_selected {
                list_selected_style(p)
            } else {
                Style::default().fg(p.list_main_text)
            };
            let mut row = ListRow::new(*title, style)
                .secondary(*desc, Style::default().fg(p.list_secondary_text))
                .selected_style(list_selected_style(p));
            if let Some(ch) = shortcut {
                row = row.shortcut(*ch);
            }
            row
        })
        .collect();
    for (idx, path) in app.recent.iter().take(3).enumerate() {
        let selected = idx + 5 == app.main_selected;
        let style = if selected {
            list_selected_style(p)
        } else {
            Style::default().fg(p.list_main_text)
        };
        let label = std::path::Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        rows.push(
            ListRow::new(format!("↺ {label}"), style)
                .secondary(
                    format!("Recent vault · {path}"),
                    Style::default().fg(p.list_secondary_text),
                )
                .selected_style(list_selected_style(p)),
        );
    }
    let list_area = Rect::new(list_x, list_top, list_width, list_height.min(ri.height));
    draw_list_plain(
        buf,
        list_area,
        p,
        &rows,
        ListRenderState {
            offset: 0,
            selected: app.main_selected,
            focused: true,
            show_shortcuts: true,
        },
    );
}

fn draw_vaults_page(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let left_w = area.width / 2;
    let dirs_area = Rect::new(area.x, area.y, left_w, area.height);
    let files_area = Rect::new(
        area.x + left_w,
        area.y,
        area.width.saturating_sub(left_w),
        area.height,
    );
    let dirs_title = format!("Directories ({})", app.cwd.display());
    let dir_border = if app.vault_focus == 0 && app.overlay.is_none() {
        p.focus
    } else {
        p.border
    };
    let dir_rows: Vec<ListRow> = app
        .vault_dirs
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let selected = idx == app.vault_dir_selected;
            let main = if entry.name == "." {
                "📁 . (current)".to_string()
            } else {
                format!("📁 {}", entry.name)
            };
            let style = if selected {
                list_selected_style(p)
            } else {
                Style::default().fg(p.list_main_text)
            };
            let mut row = ListRow::new(main, style)
                .secondary(
                    if entry.name == "." {
                        "Current directory"
                    } else {
                        ""
                    },
                    Style::default().fg(p.list_secondary_text),
                )
                .selected_style(list_selected_style(p));
            if false {
                row.shortcut = None;
            }
            row
        })
        .collect();
    draw_list(
        buf,
        dirs_area,
        &dirs_title,
        dir_border,
        p.accent_bright,
        p,
        &dir_rows,
        ListRenderState {
            offset: 0,
            selected: app.vault_dir_selected,
            focused: app.vault_focus == 0 && app.overlay.is_none(),
            show_shortcuts: false,
        },
    );
    let mut files_title = format!("Vault Files ({})", app.vault_display_dir.display());
    if !app.vault_filter.is_empty() {
        files_title.push_str(&format!(" [filter: {}]", app.vault_filter));
    }
    let file_border = if app.vault_focus == 1 && app.overlay.is_none() {
        p.focus
    } else {
        p.border
    };
    let file_rows: Vec<ListRow> = if app.vault_files.is_empty() {
        let placeholder = if app.vault_filter.is_empty() {
            "📄 No vault files found"
        } else {
            "📄 No vault files match filter"
        };
        let hint = if app.vault_filter.is_empty() {
            "Press a to create a vault or m for actions"
        } else {
            "Press / to clear or change the filter"
        };
        vec![
            ListRow::new(placeholder, Style::default().fg(p.list_main_text))
                .secondary(hint, Style::default().fg(p.list_secondary_text))
                .selected_style(list_selected_style(p)),
        ]
    } else {
        app.vault_files
            .iter()
            .enumerate()
            .map(|(idx, file)| {
                let selected = idx == app.vault_file_selected;
                let style = if selected {
                    list_selected_style(p)
                } else {
                    Style::default().fg(p.list_main_text)
                };
                let color = if selected {
                    p.list_selected_text
                } else if file.accessible {
                    p.success
                } else {
                    p.error
                };
                let mut row = ListRow::new(format!("📄 {}", file.name), style)
                    .secondary("", Style::default().fg(p.list_secondary_text))
                    .selected_style(list_selected_style(p));
                if !selected {
                    row.style = Style::default().fg(color);
                }
                row
            })
            .collect()
    };
    draw_list(
        buf,
        files_area,
        &files_title,
        file_border,
        p.accent_bright,
        p,
        &file_rows,
        ListRenderState {
            offset: 0,
            selected: app.vault_file_selected,
            focused: app.vault_focus == 1 && app.overlay.is_none(),
            show_shortcuts: false,
        },
    );
}

fn draw_vault_view_page(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let Some((path, vault, _)) = &app.vault else {
        put(
            buf,
            area.x,
            area.y,
            area.width,
            "No vault selected.",
            Style::default().fg(p.text_primary),
        );
        return;
    };
    let metadata_h = ((area.height as u32 * 30) / 100) as u16;
    let remaining = area.height.saturating_sub(metadata_h);
    let access_h = ((remaining as u32 * 30) / 70) as u16;
    let items_h = remaining.saturating_sub(access_h);
    let view_modal = app.overlay.is_some();
    let meta_area = Rect::new(area.x, area.y, area.width, metadata_h);
    let access_area = Rect::new(area.x, area.y + metadata_h, area.width, access_h);
    let items_area = Rect::new(area.x, area.y + metadata_h + access_h, area.width, items_h);
    let detail_rows = vec![vec![
        TableCell::new(
            "Property",
            Style::default()
                .fg(p.table_header)
                .add_modifier(Modifier::BOLD),
        ),
        TableCell::new(
            "Value",
            Style::default()
                .fg(p.table_header)
                .add_modifier(Modifier::BOLD),
        ),
    ]];
    let _ = detail_rows;
    let metadata_table = TableSpec {
        headers: vec![
            TableCell::new(
                "Property",
                Style::default()
                    .fg(p.table_header)
                    .add_modifier(Modifier::BOLD),
            ),
            TableCell::new(
                "Value",
                Style::default()
                    .fg(p.table_header)
                    .add_modifier(Modifier::BOLD),
            ),
        ],
        rows: vec![
            vec![
                TableCell::new("Vault Path", Style::default().fg(p.table_label)),
                TableCell::new(path.clone(), Style::default().fg(p.table_value)),
            ],
            vec![
                TableCell::new("Vault Name", Style::default().fg(p.table_label)),
                TableCell::new(vault.name(), Style::default().fg(p.table_value)),
            ],
            vec![
                TableCell::new("Namespace", Style::default().fg(p.table_label)),
                if vault.namespace().is_empty() {
                    TableCell::new("-", Style::default().fg(p.text_muted))
                } else {
                    TableCell::new(
                        format!(" {}", vault.namespace()),
                        Style::default().fg(p.table_value),
                    )
                },
            ],
            vec![
                TableCell::new("Status", Style::default().fg(p.table_label)),
                if vault.is_locked() {
                    TableCell::new("Locked (press l to unlock)", Style::default().fg(p.warning))
                } else {
                    TableCell::new("Unlocked", Style::default().fg(p.success))
                },
            ],
            vec![
                TableCell::new("Public Key", Style::default().fg(p.table_label)),
                TableCell::new(
                    vault.spec.config.public_key.clone(),
                    Style::default().fg(p.table_value),
                ),
            ],
            vec![
                TableCell::new("Number of Accessors", Style::default().fg(p.table_label)),
                TableCell::new(
                    vault
                        .list_accessors()
                        .map(|a| a.len())
                        .unwrap_or(0)
                        .to_string(),
                    Style::default().fg(p.table_value),
                ),
            ],
        ],
        max_widths: vec![20, 0],
        expand_last: true,
    };
    draw_table(
        buf,
        meta_area,
        "Metadata",
        if app.vault_view_focus == 0 && !view_modal {
            p.focus
        } else {
            p.border
        },
        p.accent_bright,
        p,
        &metadata_table,
        if app.vault_view_focus == 0 && !view_modal {
            app.vault_detail_selected
        } else {
            0
        },
        app.vault_view_focus == 0 && !view_modal,
    );
    let accessors = app.vault_accessors();
    let mut access_rows: Vec<Vec<TableCell>> = Vec::new();
    if accessors.is_empty() {
        access_rows.push(vec![
            TableCell::new(
                "No accessors found — press e to edit vault access",
                Style::default().fg(p.table_empty),
            ),
            TableCell::new("", Style::default().fg(p.table_empty)),
            TableCell::new("", Style::default().fg(p.table_empty)),
            TableCell::new("", Style::default().fg(p.table_empty)),
        ]);
    } else {
        for entry in &accessors {
            let type_color = match entry.kind.as_str() {
                "Self" => p.success,
                "Root" => p.accent_bright,
                "User" => p.info,
                "Service" => p.table_type,
                _ => p.warning,
            };
            access_rows.push(vec![
                TableCell::new(entry.kind.clone(), Style::default().fg(type_color)),
                TableCell::new(entry.name.clone(), Style::default().fg(p.table_name)),
                TableCell::new(entry.email.clone(), Style::default().fg(p.table_email)),
                TableCell::new(entry.key.clone(), Style::default().fg(p.table_key)),
            ]);
        }
    }
    let access_table = TableSpec {
        headers: vec![
            TableCell::new(
                "Type",
                Style::default()
                    .fg(p.table_header)
                    .add_modifier(Modifier::BOLD),
            ),
            TableCell::new(
                "Name",
                Style::default()
                    .fg(p.table_header)
                    .add_modifier(Modifier::BOLD),
            ),
            TableCell::new(
                "Email",
                Style::default()
                    .fg(p.table_header)
                    .add_modifier(Modifier::BOLD),
            ),
            TableCell::new(
                "Public Key",
                Style::default()
                    .fg(p.table_header)
                    .add_modifier(Modifier::BOLD),
            ),
        ],
        rows: access_rows,
        max_widths: vec![8, 30, 30, 0],
        expand_last: true,
    };
    draw_table(
        buf,
        access_area,
        "Access",
        if app.vault_view_focus == 1 && !view_modal {
            p.focus
        } else {
            p.border
        },
        p.accent_bright,
        p,
        &access_table,
        if app.vault_view_focus == 1 && !accessors.is_empty() && !view_modal {
            app.vault_accessor_selected + 1
        } else {
            0
        },
        app.vault_view_focus == 1 && !view_modal,
    );
    let items = app.visible_vault_items();
    let mut item_rows: Vec<Vec<TableCell>> = Vec::new();
    if items.is_empty() {
        let msg = if app.vault_item_filter.is_empty() {
            "No items found — press a to add a secret"
        } else {
            "No matching secrets — press / to change filter"
        };
        item_rows.push(vec![
            TableCell::new(msg, Style::default().fg(p.table_empty)),
            TableCell::new("", Style::default().fg(p.table_empty)),
            TableCell::new("", Style::default().fg(p.table_empty)),
        ]);
    } else {
        for item in &items {
            let type_color = if item.plaintext {
                p.table_type
            } else if item.error {
                p.table_error
            } else {
                p.accent_bright
            };
            let value_color = if item.concealed {
                p.table_masked
            } else if item.error {
                p.table_error
            } else {
                p.table_value
            };
            item_rows.push(vec![
                TableCell::new(item.name.clone(), Style::default().fg(p.table_name)),
                TableCell::new(item.kind.clone(), Style::default().fg(type_color)),
                TableCell::new(item.on_screen(), Style::default().fg(value_color)),
            ]);
        }
    }
    let mut items_title = "Items".to_string();
    if !app.vault_item_filter.is_empty() {
        items_title = format!("Items [filter: {}]", app.vault_item_filter);
    }
    let items_table = TableSpec {
        headers: vec![
            TableCell::new(
                "Name",
                Style::default()
                    .fg(p.table_header)
                    .add_modifier(Modifier::BOLD),
            ),
            TableCell::new(
                "Type",
                Style::default()
                    .fg(p.table_header)
                    .add_modifier(Modifier::BOLD),
            ),
            TableCell::new(
                "Value",
                Style::default()
                    .fg(p.table_header)
                    .add_modifier(Modifier::BOLD),
            ),
        ],
        rows: item_rows,
        max_widths: if items.is_empty() {
            vec![40, 12, 0]
        } else {
            vec![25, 12, 0]
        },
        expand_last: true,
    };
    draw_table(
        buf,
        items_area,
        &items_title,
        if app.vault_view_focus == 2 && !view_modal {
            p.focus
        } else {
            p.border
        },
        p.accent_bright,
        p,
        &items_table,
        if app.vault_view_focus == 2 && !items.is_empty() && !view_modal {
            app.vault_item_selected
        } else {
            0
        },
        app.vault_view_focus == 2 && !view_modal,
    );
}

fn draw_profiles_page(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let left_w = ((area.width as u32 * 2) / 5) as u16;
    let left_area = Rect::new(area.x, area.y, left_w, area.height);
    let right_area = Rect::new(
        area.x + left_w,
        area.y,
        area.width.saturating_sub(left_w),
        area.height,
    );
    let title = if app.profile_filter.is_empty() {
        "Profiles".to_string()
    } else {
        format!("Profiles [filter: {}]", app.profile_filter)
    };
    let active = app.active_profile_name().unwrap_or_default();
    let rows: Vec<ListRow> = if app.profile_list.is_empty() {
        vec![
            ListRow::new("No profiles found", Style::default().fg(p.list_main_text))
                .secondary(
                    "Press a to create one from a git or http remote",
                    Style::default().fg(p.list_secondary_text),
                )
                .selected_style(list_selected_style(p)),
        ]
    } else {
        app.profile_list
            .iter()
            .enumerate()
            .map(|(idx, name)| {
                let is_active = name == &active;
                let selected = idx == app.profile_selected;
                let main = if is_active {
                    format!("★ {name}")
                } else {
                    name.clone()
                };
                let desc = if is_active {
                    "Active profile"
                } else {
                    "Press Enter to activate"
                };
                let style = if selected {
                    list_selected_style(p)
                } else {
                    Style::default().fg(p.list_main_text)
                };
                ListRow::new(main, style)
                    .secondary(desc, Style::default().fg(p.list_secondary_text))
                    .selected_style(list_selected_style(p))
            })
            .collect()
    };
    draw_list(
        buf,
        left_area,
        &title,
        if app.overlay.is_none() {
            p.focus
        } else {
            p.border
        },
        p.accent_bright,
        p,
        &rows,
        ListRenderState {
            offset: 0,
            selected: app.profile_selected,
            focused: app.overlay.is_none(),
            show_shortcuts: false,
        },
    );
    let details_rows;
    if let Some(name) = app.profile_list.get(app.profile_selected) {
        let status = if name == &active {
            "Active"
        } else {
            "Inactive"
        };
        details_rows = vec![
            vec![
                TableCell::new(
                    "Property",
                    Style::default()
                        .fg(p.table_header)
                        .add_modifier(Modifier::BOLD),
                ),
                TableCell::new(
                    "Value",
                    Style::default()
                        .fg(p.table_header)
                        .add_modifier(Modifier::BOLD),
                ),
            ],
            vec![
                TableCell::new("Name", Style::default().fg(p.table_label)),
                TableCell::new(name.clone(), Style::default().fg(p.table_value)),
            ],
            vec![
                TableCell::new("Status", Style::default().fg(p.table_label)),
                TableCell::new(status, Style::default().fg(p.table_value)),
            ],
            vec![
                TableCell::new("Total Profiles", Style::default().fg(p.table_label)),
                TableCell::new(
                    app.profile_list.len().to_string(),
                    Style::default().fg(p.table_value),
                ),
            ],
            vec![
                TableCell::new("Local Data", Style::default().fg(p.table_label)),
                TableCell::new(
                    "Stored under the SLV app data directory",
                    Style::default().fg(p.table_value),
                ),
            ],
        ];
    } else {
        details_rows = vec![
            vec![
                TableCell::new(
                    "Property",
                    Style::default()
                        .fg(p.table_header)
                        .add_modifier(Modifier::BOLD),
                ),
                TableCell::new(
                    "Value",
                    Style::default()
                        .fg(p.table_header)
                        .add_modifier(Modifier::BOLD),
                ),
            ],
            vec![
                TableCell::new("No profile selected", Style::default().fg(p.table_empty)),
                TableCell::new("", Style::default().fg(p.table_empty)),
            ],
        ];
    }
    let table = TableSpec {
        headers: Vec::new(),
        rows: details_rows,
        max_widths: vec![22, 0],
        expand_last: true,
    };
    // The first row is the header row; draw_table expects headers separately.
    let headers = table.rows.first().cloned().unwrap_or_default();
    let body = table.rows.iter().skip(1).cloned().collect::<Vec<_>>();
    let spec = TableSpec {
        headers,
        rows: body,
        max_widths: vec![22, 0],
        expand_last: true,
    };
    draw_table(
        buf,
        right_area,
        "Profile Details",
        p.border,
        p.accent_bright,
        p,
        &spec,
        0,
        false,
    );
}

fn environment_fields(
    env: Option<&Environment>,
    centered_empty: bool,
    p: &Palette,
    revealed: bool,
) -> Vec<Vec<TableCell>> {
    let _ = centered_empty;
    match env {
        Some(env) => {
            let mut rows = Vec::new();
            rows.push(vec![
                TableCell::new("Name:", Style::default().fg(p.table_label)),
                TableCell::new(
                    if env.name.is_empty() {
                        "Unnamed"
                    } else {
                        &env.name
                    },
                    Style::default().fg(p.table_value),
                ),
            ]);
            if !env.env_type.is_empty() {
                rows.push(vec![
                    TableCell::new("Type:", Style::default().fg(p.table_label)),
                    TableCell::new(env.env_type.clone(), Style::default().fg(p.table_value)),
                ]);
            }
            if !env.email.is_empty() {
                rows.push(vec![
                    TableCell::new("Email:", Style::default().fg(p.table_label)),
                    TableCell::new(env.email.clone(), Style::default().fg(p.table_value)),
                ]);
            }
            if !env.tags.is_empty() {
                rows.push(vec![
                    TableCell::new("Tags:", Style::default().fg(p.table_label)),
                    TableCell::new(env.tags.join(", "), Style::default().fg(p.table_value)),
                ]);
            }
            if !env.public_key.is_empty() {
                rows.push(vec![
                    TableCell::new("Public Key:", Style::default().fg(p.table_label)),
                    TableCell::new(env.public_key.clone(), Style::default().fg(p.table_value)),
                ]);
            }
            let eds = envproviders::shareable_definition(env).unwrap_or_default();
            for (label, value) in [("EDS", &eds), ("Secret Binding", &env.binding)] {
                if !value.is_empty() {
                    rows.push(vec![
                        TableCell::new(format!("{label}:"), Style::default().fg(p.table_label)),
                        TableCell::new(
                            env_value(env, label, value, revealed),
                            Style::default().fg(p.table_value),
                        ),
                    ]);
                }
            }
            rows
        }
        None => vec![vec![
            TableCell::new(
                "No environment configured",
                Style::default().fg(p.text_muted),
            ),
            TableCell::new(
                "This environment is not available.",
                Style::default().fg(p.text_muted),
            ),
        ]],
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_env_info_table(
    buf: &mut Buffer,
    area: Rect,
    title: &str,
    env: Option<&Environment>,
    palette: &Palette,
    focused: bool,
    selected_row: usize,
    revealed: bool,
) {
    if let Some(env) = env {
        let rows = environment_fields(Some(env), false, palette, revealed && focused);
        let spec = TableSpec {
            headers: Vec::new(),
            rows,
            max_widths: vec![15, 0],
            expand_last: true,
        };
        draw_table(
            buf,
            area,
            title,
            if focused {
                palette.focus
            } else {
                palette.border
            },
            palette.accent_bright,
            palette,
            &spec,
            selected_row + 1,
            focused,
        );
        return;
    }
    draw_panel(
        buf,
        area,
        PanelStyle {
            title,
            focused,
            border: if focused {
                palette.focus
            } else {
                palette.border
            },
            title_color: palette.accent_bright,
            title_align: Align::Left,
            background: palette.background,
        },
    );
    let inner_area = inner(area);
    if inner_area.width == 0 || inner_area.height == 0 {
        return;
    }
    let line1 = "No environment configured";
    let line2 = "This environment is not available.";
    let col_width =
        (UnicodeWidthStr::width(line1) as u16).max(UnicodeWidthStr::width(line2) as u16);
    let pad = col_width / 2 - UnicodeWidthStr::width(line1) as u16 / 2;
    put(
        buf,
        inner_area.x + pad,
        inner_area.y,
        inner_area.width.saturating_sub(pad),
        line1,
        Style::default().fg(palette.text_muted),
    );
    if inner_area.height > 1 {
        put(
            buf,
            inner_area.x,
            inner_area.y + 1,
            inner_area.width,
            line2,
            Style::default().fg(palette.text_muted),
        );
    }
}

fn draw_environments_page(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let top_h = 8u16.min(area.height.saturating_sub(4));
    let top = Rect::new(area.x, area.y, area.width, top_h);
    let bottom = Rect::new(
        area.x,
        area.y + top_h,
        area.width,
        area.height.saturating_sub(top_h),
    );
    let half = area.width / 2;
    let session_area = Rect::new(top.x, top.y, half, top.height);
    let self_area = Rect::new(
        top.x + half,
        top.y,
        top.width.saturating_sub(half),
        top.height,
    );
    let session_env = app.session_environment();
    let self_env = app.self_environment();
    let session_focus =
        session_env.is_some() && app.env_focus == EnvFocus::Session && app.overlay.is_none();
    let self_focus =
        self_env.is_some() && app.env_focus == EnvFocus::SelfEnv && app.overlay.is_none();
    draw_env_info_table(
        buf,
        session_area,
        "Session Environment",
        session_env.as_ref(),
        p,
        session_focus,
        app.env_session_selected,
        app.is_revealed(),
    );
    draw_env_info_table(
        buf,
        self_area,
        "Self Environment",
        self_env.as_ref(),
        p,
        self_focus,
        app.env_self_selected,
        app.is_revealed(),
    );
    let (browse_title, details_env): (String, Option<&Environment>) = match &app.env_view {
        EnvView::List => ("Browse Environments".to_string(), None),
        EnvView::Details(env) => (
            format!(
                "Environment: {}",
                if env.name.is_empty() {
                    "Unnamed"
                } else {
                    &env.name
                }
            ),
            Some(env),
        ),
        EnvView::Eds(env) => ("Environment from EDS".to_string(), Some(env)),
    };
    draw_panel(
        buf,
        bottom,
        PanelStyle {
            title: &browse_title,
            focused: app.overlay.is_none()
                && (app.env_focus != EnvFocus::Session && app.env_focus != EnvFocus::SelfEnv
                    || details_env.is_some()),
            border: if app.overlay.is_none()
                && (app.env_focus != EnvFocus::Session && app.env_focus != EnvFocus::SelfEnv
                    || details_env.is_some())
            {
                p.focus
            } else {
                p.border
            },
            title_color: p.accent_bright,
            title_align: Align::Left,
            background: p.background,
        },
    );
    let bi = inner(bottom);
    if bi.width == 0 || bi.height < 4 {
        return;
    }
    if let Some(edit) = &app.env_edit {
        let form_h = 8u16.min(bi.height.saturating_sub(3));
        let details_h = bi.height.saturating_sub(form_h);
        let details_area = Rect::new(bi.x, bi.y, bi.width, details_h);
        let form_area = Rect::new(bi.x, bi.y + details_h, bi.width, form_h);
        if let EnvView::Details(env) = &app.env_view {
            let rows = environment_fields(Some(env), false, p, false);
            let spec = TableSpec {
                headers: Vec::new(),
                rows,
                max_widths: vec![15, 0],
                expand_last: true,
            };
            draw_table(
                buf,
                details_area,
                "",
                p.border,
                p.accent_bright,
                p,
                &spec,
                app.env_details_selected + 1,
                false,
            );
        }
        let fields = vec![FormField::text(&format!("{}:", edit.field), &edit.value).width(50)];
        let focus_index = if edit.focus == 0 {
            0
        } else {
            fields.len() + edit.focus - 1
        };
        draw_go_form(
            buf,
            form_area,
            &format!("Edit {}", edit.field),
            Align::Left,
            &fields,
            &["Cancel", "Push to Profile", "Save Locally"],
            focus_index,
            p,
            None,
            true,
        );
        return;
    }
    let is_eds = matches!(app.env_view, EnvView::Eds(_));
    let details_revealed =
        app.is_revealed() && app.overlay.is_none() && app.env_focus == EnvFocus::Details;
    if let Some(env) = details_env
        && !is_eds
    {
        let all_rows = environment_fields(Some(env), false, p, details_revealed);
        let spec = TableSpec {
            headers: Vec::new(),
            rows: all_rows,
            max_widths: vec![15, 0],
            expand_last: true,
        };
        draw_table(
            buf,
            bi,
            "",
            if app.overlay.is_none() && app.env_focus == EnvFocus::Details {
                p.focus
            } else {
                p.border
            },
            p.accent_bright,
            p,
            &spec,
            app.env_details_selected + 1,
            app.overlay.is_none() && app.env_focus == EnvFocus::Details,
        );
        return;
    }
    // Search field (3 rows including border)
    let search_area = Rect::new(bi.x, bi.y, bi.width, 3.min(bi.height));
    draw_panel(
        buf,
        search_area,
        PanelStyle {
            title: "",
            focused: app.overlay.is_none() && app.env_focus == EnvFocus::Search,
            border: if app.overlay.is_none() && app.env_focus == EnvFocus::Search {
                p.focus
            } else {
                p.border
            },
            title_color: p.accent_bright,
            title_align: Align::Left,
            background: p.background,
        },
    );
    let si = inner(search_area);
    if si.width > 0 {
        let label = "Search: ";
        let lw = put(
            buf,
            si.x,
            si.y,
            si.width,
            label,
            Style::default().fg(p.accent_bright),
        );
        if !app.env_query.is_empty() {
            let field_width = si.width.saturating_sub(lw).saturating_sub(1) as usize;
            let query_len = UnicodeWidthStr::width(app.env_query.as_str());
            let skip = query_len.saturating_sub(field_width);
            let display: String = app.env_query.chars().skip(skip).collect();
            let w = put(
                buf,
                si.x + lw,
                si.y,
                si.width.saturating_sub(lw),
                &display,
                Style::default().fg(p.form_field_text).bg(p.background_dark),
            );
            if app.env_focus == EnvFocus::Search {
                let cursor_x = (si.x + lw + w).min(si.x + si.width.saturating_sub(1));
                put(
                    buf,
                    cursor_x,
                    si.y,
                    1,
                    " ",
                    Style::default().bg(p.text_primary).fg(p.background),
                );
            }
        } else {
            put(
                buf,
                si.x + lw,
                si.y,
                si.width.saturating_sub(lw),
                "Type to search environments... (Or enter EDS to parse)",
                Style::default().fg(p.text_muted),
            );
        }
    }
    let rest = Rect::new(
        bi.x,
        bi.y + search_area.height,
        bi.width,
        bi.height.saturating_sub(search_area.height),
    );
    if let Some(env) = details_env {
        let all_rows = environment_fields(Some(env), false, p, details_revealed);
        let spec = TableSpec {
            headers: Vec::new(),
            rows: all_rows,
            max_widths: vec![15, 0],
            expand_last: true,
        };
        draw_table(
            buf,
            rest,
            "",
            if app.overlay.is_none() && app.env_focus == EnvFocus::Details {
                p.focus
            } else {
                p.border
            },
            p.accent_bright,
            p,
            &spec,
            app.env_details_selected + 1,
            app.overlay.is_none() && app.env_focus == EnvFocus::Details,
        );
        return;
    }
    let list_rows: Vec<ListRow> = if app.env_list.is_empty() {
        let (main, secondary) = if let Some((main, secondary)) = &app.env_placeholder {
            (main.clone(), secondary.clone())
        } else if app.active_profile_name().is_none() {
            (
                "No active profile".to_string(),
                "Create or activate a profile from the Profiles page".to_string(),
            )
        } else if !app.env_query.is_empty() {
            (
                "No environments found".to_string(),
                format!("No environments match: {}", app.env_query),
            )
        } else {
            (
                "No environments found".to_string(),
                "Press a to create one or paste an EDS in the search box".to_string(),
            )
        };
        vec![
            ListRow::new(main, Style::default().fg(p.list_main_text))
                .secondary(secondary, Style::default().fg(p.list_secondary_text))
                .selected_style(list_selected_style(p)),
        ]
    } else {
        app.env_list
            .iter()
            .enumerate()
            .map(|(idx, env)| {
                let selected = idx == app.env_selected;
                let style = if selected {
                    list_selected_style(p)
                } else {
                    Style::default().fg(p.list_main_text)
                };
                ListRow::new(format!("🔍 {}", env.name), style)
                    .secondary(
                        format!("Type: {} | Email: {}", env.env_type, env.email),
                        Style::default().fg(p.list_secondary_text),
                    )
                    .selected_style(list_selected_style(p))
            })
            .collect()
    };
    draw_list(
        buf,
        rest,
        "Results",
        if app.overlay.is_none() && app.env_focus == EnvFocus::Results {
            p.focus
        } else {
            p.border
        },
        p.accent_bright,
        p,
        &list_rows,
        ListRenderState {
            offset: 0,
            selected: app.env_selected,
            focused: app.overlay.is_none() && app.env_focus == EnvFocus::Results,
            show_shortcuts: false,
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_wizard_form(
    buf: &mut Buffer,
    area: Rect,
    title: &str,
    fields: &[FormField],
    buttons: &[&str],
    focus: usize,
    palette: &Palette,
    note: Option<&str>,
    focused: bool,
) {
    draw_go_form(
        buf,
        area,
        title,
        Align::Left,
        fields,
        buttons,
        focus,
        palette,
        note,
        focused,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_go_form(
    buf: &mut Buffer,
    box_area: Rect,
    title: &str,
    title_align: Align,
    fields: &[FormField],
    buttons: &[&str],
    focus: usize,
    palette: &Palette,
    note: Option<&str>,
    focused_panel: bool,
) {
    draw_panel(
        buf,
        box_area,
        PanelStyle {
            title,
            focused: focused_panel,
            border: if focused_panel {
                palette.focus
            } else {
                palette.border
            },
            title_color: palette.accent_bright,
            title_align,
            background: palette.background,
        },
    );
    let panel_inner = inner(box_area);
    if panel_inner.width <= 2 || panel_inner.height <= 2 {
        return;
    }
    let content = Rect::new(
        panel_inner.x + 1,
        panel_inner.y + 1,
        panel_inner.width.saturating_sub(2),
        panel_inner.height.saturating_sub(2),
    );
    if content.width == 0 || content.height == 0 {
        return;
    }
    let form_palette = theme::style_form_palette();
    let max_label_width = fields
        .iter()
        .map(|f| UnicodeWidthStr::width(f.label.as_str()) as u16)
        .max()
        .unwrap_or(0)
        + 1;
    let mut y = content.y;
    let bottom = content.y + content.height;
    for (idx, field) in fields.iter().enumerate() {
        let focused = idx == focus;
        let height = field_height(field);
        if y < bottom {
            match field.kind {
                FieldKind::Checkbox => {
                    let label_style = if field.disabled {
                        Style::default().fg(form_palette.form_disabled_text)
                    } else {
                        Style::default().fg(form_palette.form_label)
                    };
                    put(buf, content.x, y, content.width, &field.label, label_style);
                    let mark = if field.as_bool() {
                        field.check_char.as_str()
                    } else {
                        " "
                    };
                    if content.x + max_label_width < content.x + content.width {
                        let style = if field.disabled {
                            Style::default().fg(form_palette.form_disabled_text)
                        } else {
                            Style::default().fg(form_palette.form_field_text)
                        };
                        put(
                            buf,
                            content.x + max_label_width,
                            y,
                            content.width.saturating_sub(max_label_width),
                            mark,
                            style,
                        );
                    }
                }
                FieldKind::TextArea => {
                    let label_style = Style::default().fg(form_palette.form_label);
                    put(
                        buf,
                        content.x,
                        y,
                        max_label_width.min(content.width),
                        &field.label,
                        label_style,
                    );
                    let value_x = content.x + max_label_width;
                    let value_w = content.width.saturating_sub(max_label_width);
                    let style = Style::default()
                        .fg(form_palette.form_field_text)
                        .bg(form_palette.background_dark);
                    for line_idx in 0..height {
                        if y + line_idx >= bottom {
                            break;
                        }
                        fill(buf, Rect::new(value_x, y + line_idx, value_w, 1), style);
                    }
                    let (text, style) = if field.value.is_empty() {
                        (&field.placeholder, style.fg(palette.text_muted))
                    } else {
                        (&field.value, style)
                    };
                    let lines = wrap_text(text, value_w.max(1));
                    for (i, line) in lines.iter().take(height as usize).enumerate() {
                        if y + i as u16 >= bottom {
                            break;
                        }
                        put(buf, value_x, y + i as u16, value_w, line, style);
                    }
                }
                FieldKind::Info => {
                    let label_style = Style::default().fg(form_palette.form_label);
                    put(
                        buf,
                        content.x,
                        y,
                        max_label_width.min(content.width),
                        &field.label,
                        label_style,
                    );
                    let value_x = content.x + max_label_width;
                    let value_w = field.field_width.min(content.x + content.width - value_x);
                    let lines = wrap_text(&field.value, value_w.max(1));
                    let shown = lines.last().map(String::as_str).unwrap_or("");
                    put(
                        buf,
                        value_x,
                        y,
                        value_w,
                        shown,
                        Style::default().fg(form_palette.form_field_text),
                    );
                }
                FieldKind::Text | FieldKind::Password => {
                    let label_style = if field.disabled {
                        Style::default().fg(form_palette.form_disabled_text)
                    } else {
                        Style::default().fg(form_palette.form_label)
                    };
                    put(
                        buf,
                        content.x,
                        y,
                        max_label_width.min(content.width),
                        &field.label,
                        label_style,
                    );
                    let value_x = content.x + max_label_width;
                    let value_w = field
                        .field_width
                        .min((content.x + content.width).saturating_sub(value_x));
                    if value_w > 0 {
                        let field_style = Style::default()
                            .fg(if field.disabled {
                                form_palette.form_disabled_text
                            } else {
                                form_palette.form_field_text
                            })
                            .bg(form_palette.background_dark);
                        fill(buf, Rect::new(value_x, y, value_w, 1), field_style);
                        let shown = match field.kind {
                            FieldKind::Password => "*".repeat(field.value.chars().count()),
                            _ => field.value.clone(),
                        };
                        if field.disabled {
                            // Go disables input fields without showing their text.
                            if !field.value.is_empty() {
                                put(
                                    buf,
                                    value_x,
                                    y,
                                    value_w,
                                    &shown,
                                    Style::default()
                                        .fg(form_palette.form_disabled_text)
                                        .bg(form_palette.background_dark),
                                );
                            }
                        } else if !shown.is_empty() {
                            put(buf, value_x, y, value_w, &shown, field_style);
                        } else if !field.placeholder.is_empty() {
                            put(
                                buf,
                                value_x,
                                y,
                                value_w,
                                &field.placeholder,
                                Style::default()
                                    .fg(palette.text_muted)
                                    .bg(form_palette.background_dark),
                            );
                        }
                        if focused
                            && !field.disabled
                            && !(shown.is_empty() && !field.placeholder.is_empty())
                        {
                            let shown_len = if shown.is_empty() {
                                0
                            } else {
                                UnicodeWidthStr::width(shown.as_str()) as u16
                            };
                            let cursor_x = value_x + shown_len.min(value_w.saturating_sub(1));
                            let cursor_style = Style::default()
                                .bg(form_palette.form_field_text)
                                .fg(form_palette.background_dark);
                            put(buf, cursor_x, y, 1, " ", cursor_style);
                        }
                    }
                }
            }
        }
        y = y.saturating_add(height).saturating_add(1);
    }
    if let Some(note) = note {
        y = y.saturating_add(1);
        if y < bottom {
            for line in wrap_text(note, content.width) {
                if y >= bottom {
                    break;
                }
                put(
                    buf,
                    content.x,
                    y,
                    content.width,
                    &line,
                    Style::default().fg(palette.text_primary),
                );
                y += 1;
            }
        }
    }
    if !buttons.is_empty() {
        let total_w: u16 = buttons
            .iter()
            .map(|b| UnicodeWidthStr::width(*b) as u16 + 4 + 1)
            .sum::<u16>()
            .saturating_sub(1);
        let mut bx = content.x + content.width.saturating_sub(total_w) / 2;
        if y < bottom {
            for (idx, label) in buttons.iter().enumerate() {
                let focused = focus == fields.len() + idx;
                let text = format!("  {label}  ");
                let style = if focused {
                    Style::default()
                        .fg(palette.text_primary)
                        .bg(palette.accent_bright)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(palette.text_primary).bg(palette.accent)
                };
                let w = UnicodeWidthStr::width(text.as_str()) as u16;
                if bx < content.x + content.width {
                    put(buf, bx, y, content.x + content.width - bx, &text, style);
                }
                bx = bx.saturating_add(w + 1);
            }
        }
    }
}

fn put_centered_floor(buf: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) {
    let text_width = UnicodeWidthStr::width(text) as u16;
    let start = x + width.saturating_sub(text_width) / 2;
    put(
        buf,
        start,
        y,
        width.saturating_sub(start.saturating_sub(x)),
        text,
        style,
    );
}

fn draw_new_environment_page(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let wizard = &app.env_wizard;
    let steps = ["Provider", "Metadata", "Config", "Review", "Result"];
    let step_parts: Vec<String> = steps
        .iter()
        .enumerate()
        .map(|(idx, step)| {
            if idx == wizard.step {
                format!("● {step}")
            } else if idx < wizard.step {
                format!("✓ {step}")
            } else {
                format!("○ {step}")
            }
        })
        .collect();
    let line = step_parts.join("  →  ");
    let line_width = UnicodeWidthStr::width(line.as_str()) as u16;
    let step_x = area.x + area.width.saturating_sub(line_width) / 2;
    // Draw the step indicator with colored current/completed/upcoming steps.
    let mut x = step_x;
    let step_y = area.y + 1;
    for (idx, part) in step_parts.iter().enumerate() {
        if idx > 0 {
            let arrow = "  →  ";
            let w = put(
                buf,
                x,
                step_y,
                area.x + area.width - x,
                arrow,
                Style::default().fg(p.text_secondary),
            );
            x += w;
        }
        let style = if idx == wizard.step {
            Style::default()
                .fg(p.accent_bright)
                .add_modifier(Modifier::BOLD)
        } else if idx < wizard.step {
            Style::default().fg(p.success)
        } else {
            Style::default().fg(p.text_secondary)
        };
        let w = put(buf, x, step_y, area.x + area.width - x, part, style);
        x += w;
    }
    let content = Rect::new(
        area.x,
        area.y + 3,
        area.width,
        area.height.saturating_sub(3),
    );
    let top = content.height / 5;
    let mut mid_h = content.height.saturating_sub(top * 2);
    if mid_h > 1 {
        mid_h -= 1;
    }
    let mid = Rect::new(content.x, content.y + top, content.width, mid_h);
    match wizard.step {
        0 => {
            let providers = NewEnvWizard::providers();
            let cancel_h = 3u16.min(mid.height);
            let list_h = mid.height.saturating_sub(cancel_h);
            let list_area = Rect::new(mid.x, mid.y, mid.width, list_h);
            let rows: Vec<ListRow> = providers
                .iter()
                .enumerate()
                .map(|(idx, (id, name, desc))| {
                    let selected = idx == wizard.provider_idx;
                    let style = if selected {
                        list_selected_style(p)
                    } else {
                        Style::default().fg(p.list_main_text)
                    };
                    let shortcut = match *id {
                        "password" => 'p',
                        "direct" => 'd',
                        _ => name.chars().next().unwrap_or(' '),
                    };
                    ListRow::new(*name, style)
                        .secondary(*desc, Style::default().fg(p.list_secondary_text))
                        .selected_style(list_selected_style(p))
                        .shortcut(shortcut)
                })
                .collect();
            let focused = app.overlay.is_none();
            draw_list(
                buf,
                list_area,
                " Select Provider ",
                if focused { p.focus } else { p.border },
                p.accent_bright,
                p,
                &rows,
                ListRenderState {
                    offset: 0,
                    selected: wizard.provider_idx.min(providers.len().saturating_sub(1)),
                    focused,
                    show_shortcuts: true,
                },
            );
            let cancel_y = list_area.y + list_area.height + 1;
            let label = "  Cancel  ";
            let style = if wizard.provider_idx == providers.len() {
                Style::default()
                    .fg(p.text_primary)
                    .bg(p.accent_bright)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(p.text_primary).bg(p.accent)
            };
            let w = UnicodeWidthStr::width(label) as u16;
            let cx = mid.x + mid.width.saturating_sub(w) / 2;
            if cancel_y < mid.y + mid.height {
                put(buf, cx, cancel_y, mid.width, label, style);
            }
        }
        1 => {
            let fields = vec![
                FormField::text("Name *", &wizard.name),
                FormField::text("Email", &wizard.email),
                FormField::text("Tags (comma-separated)", &wizard.tags),
                FormField::checkbox("Quantum Safe", wizard.quantum_safe),
            ];
            draw_go_form(
                buf,
                mid,
                " Environment Metadata ",
                Align::Left,
                &fields,
                &["Next", "Back", "Cancel"],
                wizard.metadata_focus,
                p,
                None,
                app.overlay.is_none(),
            );
        }
        2 => {
            let provider_name = if wizard.provider == "direct" {
                "Direct".to_string()
            } else {
                envproviders::get_name(&wizard.provider).to_string()
            };
            let title = format!(" Configure {provider_name} Provider ");
            let fields = wizard.provider_fields.clone();
            draw_go_form(
                buf,
                mid,
                &title,
                Align::Left,
                &fields,
                &["Next", "Back", "Cancel"],
                wizard.provider_focus,
                p,
                None,
                app.overlay.is_none(),
            );
        }
        3 => {
            let provider_name = if wizard.provider == "direct" || wizard.provider.is_empty() {
                "Direct (Self-managed)".to_string()
            } else {
                envproviders::get_name(&wizard.provider).to_string()
            };
            let mut review = vec![
                "Please review your environment settings:".to_string(),
                String::new(),
                format!("Type: {}", wizard.env_type),
                format!("Name: {}", wizard.name),
            ];
            if !wizard.email.is_empty() {
                review.push(format!("Email: {}", wizard.email));
            }
            if !wizard.tags.is_empty() {
                review.push(format!("Tags: {}", wizard.tags));
            }
            review.push(format!("Quantum Safe: {}", wizard.quantum_safe));
            review.push(format!("Provider: {provider_name}"));
            let box_area = Rect::new(mid.x, mid.y, mid.width, mid.height.max(9));
            draw_panel(
                buf,
                box_area,
                PanelStyle {
                    title: " Review Environment ",
                    focused: true,
                    border: p.border,
                    title_color: p.accent_bright,
                    title_align: Align::Left,
                    background: p.background,
                },
            );
            let box_inner = inner(box_area);
            let text_area = Rect::new(
                box_inner.x,
                box_inner.y,
                box_inner.width,
                box_inner.height.saturating_sub(5),
            );
            for (row, line) in (text_area.y..).zip(review) {
                if row >= text_area.y + text_area.height {
                    break;
                }
                if let Some((label, value)) = line.split_once(": ") {
                    let lw = put(
                        buf,
                        text_area.x,
                        row,
                        text_area.width,
                        label,
                        Style::default().fg(p.accent),
                    );
                    put(
                        buf,
                        text_area.x + lw,
                        row,
                        text_area.width.saturating_sub(lw),
                        &format!(": {value}"),
                        Style::default().fg(p.text_primary),
                    );
                } else {
                    put(
                        buf,
                        text_area.x,
                        row,
                        text_area.width,
                        &line,
                        Style::default().fg(p.text_primary),
                    );
                }
            }
            let form_top = text_area.y + text_area.height;
            let form_area = Rect::new(
                box_area.x + 2,
                form_top,
                box_area.width.saturating_sub(4),
                5.min(box_area.y + box_area.height - form_top),
            );
            let fields = vec![FormField::checkbox(
                "Add to active profile",
                wizard.add_to_profile,
            )];
            draw_go_form_no_panel(
                buf,
                form_area,
                &fields,
                &["Create", "Back", "Cancel"],
                wizard.confirm_focus,
                p,
            );
        }
        _ => {
            let box_top = area.y + 2;
            let box_height = area.height.saturating_sub(2);
            let box_area = Rect::new(area.x, box_top, area.width, box_height);
            draw_panel(
                buf,
                box_area,
                PanelStyle {
                    title: "",
                    focused: app.overlay.is_none(),
                    border: p.border,
                    title_color: p.accent_bright,
                    title_align: Align::Left,
                    background: p.background,
                },
            );
            let ri = inner(box_area);
            put_centered_floor(
                buf,
                ri.x,
                ri.y,
                ri.width,
                "✓ Environment created successfully!",
                Style::default().fg(p.success),
            );
            let table_area =
                Rect::new(ri.x, ri.y + 2, ri.width, 9.min(ri.height.saturating_sub(5)));
            let revealed = app.is_revealed() && app.overlay.is_none();
            let mut result_rows = app.env_result_rows();
            let label_width = result_rows
                .iter()
                .map(|(label, _)| UnicodeWidthStr::width(label.as_str()) as u16)
                .max()
                .unwrap_or(0);
            let rows: Vec<Vec<TableCell>> = result_rows
                .drain(..)
                .map(|(label, value)| {
                    let padded = format!("{:>width$}", label, width = label_width as usize);
                    let value_color = match label.as_str() {
                        "EDS" => p.accent,
                        "Secret Key" => p.warning,
                        _ => p.text_primary,
                    };
                    let shown = match &wizard.created {
                        Some(env) => env_value(env, &label, &value, revealed),
                        None => &value,
                    };
                    vec![
                        TableCell::new(padded, Style::default().fg(p.text_secondary)),
                        TableCell::new(shown, Style::default().fg(value_color)),
                    ]
                })
                .collect();
            let spec = TableSpec {
                headers: Vec::new(),
                rows,
                max_widths: vec![label_width, 0],
                expand_last: true,
            };
            draw_table(
                buf,
                table_area,
                "",
                if wizard.result_focus_buttons {
                    p.border
                } else {
                    p.focus
                },
                p.accent_bright,
                p,
                &spec,
                wizard.result_selected + 1,
                !wizard.result_focus_buttons && app.overlay.is_none(),
            );
            let info_top = table_area.y + table_area.height;
            let mut info_lines = Vec::new();
            if !app.isolated {
                info_lines.push(("📋 EDS has been copied to clipboard".to_string(), p.success));
                info_lines.push((String::new(), p.text_primary));
            }
            let created = wizard.created.as_ref();
            let keep = if wizard.secret_key.is_some() {
                Some([
                    "⚠ IMPORTANT: This secret key is available only now!",
                    "Save it securely. You cannot retrieve it later.",
                ])
            } else if created.is_some_and(|env| env.env_type == USER) {
                Some([
                    "⚠ IMPORTANT: Save the secret binding, which the EDS doesn't contain!",
                    "Without it, your password opens nothing on another machine.",
                ])
            } else {
                None
            };
            if let Some(lines) = keep {
                info_lines.extend(lines.map(|line| (line.to_string(), p.warning)));
                info_lines.push((
                    "x shows it, c copies the selected field.".to_string(),
                    p.text_secondary,
                ));
                info_lines.push((String::new(), p.text_primary));
            }
            if wizard.add_to_profile
                && let Some(name) = app.active_profile_name()
            {
                info_lines.push((format!("✓ Added to profile: {name}"), p.success));
            }
            for (row, (line, color)) in (info_top..).zip(info_lines.iter()) {
                if row >= ri.y + ri.height {
                    break;
                }
                put_centered_floor(buf, ri.x, row, ri.width, line, Style::default().fg(*color));
            }
            let result_form_top = info_top + info_lines.len() as u16;
            let buttons = ["Create Another", "View Environments", "Done"];
            let total_w: u16 = buttons
                .iter()
                .map(|b| UnicodeWidthStr::width(*b) as u16 + 4 + 1)
                .sum::<u16>()
                .saturating_sub(1);
            let mut bx = ri.x + ri.width.saturating_sub(total_w) / 2;
            // Borderless tview Form has one row of border padding on top.
            let button_y = result_form_top + 1;
            for (idx, label) in buttons.iter().enumerate() {
                let focused = wizard.result_focus_buttons && idx == wizard.result_buttons_focus;
                let text = format!("  {label}  ");
                let style = if focused {
                    Style::default()
                        .fg(p.text_primary)
                        .bg(p.accent_bright)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(p.text_primary).bg(p.accent)
                };
                let w = UnicodeWidthStr::width(text.as_str()) as u16;
                if button_y < ri.y + ri.height {
                    put(buf, bx, button_y, ri.x + ri.width - bx, &text, style);
                }
                bx += w + 1;
            }
        }
    }
}

fn draw_go_form_no_panel(
    buf: &mut Buffer,
    area: Rect,
    fields: &[FormField],
    buttons: &[&str],
    focus: usize,
    palette: &Palette,
) {
    // The review form is a borderless form inside the review panel; render its
    // checkbox and buttons with the same padding convention as tview.
    let form_palette = theme::style_form_palette();
    if let Some(field) = fields.first() {
        let check = if field.as_bool() {
            field.check_char.as_str()
        } else {
            " "
        };
        let field_y = area.y + 1;
        put(
            buf,
            area.x,
            field_y,
            area.width,
            &field.label,
            Style::default().fg(form_palette.form_label),
        );
        let max_label = UnicodeWidthStr::width(field.label.as_str()) as u16 + 1;
        put(
            buf,
            area.x + max_label,
            field_y,
            area.width.saturating_sub(max_label),
            check,
            Style::default().fg(form_palette.form_field_text),
        );
    }
    let total_w: u16 = buttons
        .iter()
        .map(|b| UnicodeWidthStr::width(*b) as u16 + 4 + 1)
        .sum::<u16>()
        .saturating_sub(1);
    let mut bx = area.x + area.width.saturating_sub(total_w) / 2;
    let y = area.y + 3;
    for (idx, label) in buttons.iter().enumerate() {
        let focused = focus == idx + 1;
        let text = format!("  {label}  ");
        let style = if focused {
            Style::default()
                .fg(palette.text_primary)
                .bg(palette.accent_bright)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.text_primary).bg(palette.accent)
        };
        let w = UnicodeWidthStr::width(text.as_str()) as u16;
        put(buf, bx, y, area.x + area.width - bx, &text, style);
        bx += w + 1;
    }
}

fn draw_system_page(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let left_w = ((area.width as u32 * 3) / 5) as u16;
    let left_area = Rect::new(area.x, area.y, left_w, area.height);
    let right_area = Rect::new(
        area.x + left_w,
        area.y,
        area.width.saturating_sub(left_w),
        area.height,
    );
    let info = app.system_info_rows();
    let mut rows = Vec::new();
    for (idx, (label, value)) in info.iter().enumerate() {
        if idx > 0 {
            rows.push(vec![
                TableCell::new("", Style::default()),
                TableCell::new("", Style::default()),
            ]);
        }
        rows.push(vec![
            TableCell::new(label.clone(), Style::default().fg(p.info_table_label)),
            TableCell::new(value.clone(), Style::default().fg(p.table_value)),
        ]);
    }
    let spec = TableSpec {
        headers: Vec::new(),
        rows,
        max_widths: vec![18, 0],
        expand_last: true,
    };
    draw_table(
        buf,
        left_area,
        "System Information",
        p.border,
        p.accent_bright,
        p,
        &spec,
        0,
        false,
    );
    let actions = [
        ("Refresh", "Reload system information", Some('r'), false),
        (
            "Copy system info",
            "Copy the information table to clipboard",
            Some('c'),
            false,
        ),
        ("Help", "View shortcuts and help", Some('h'), false),
        (
            "Reset local installation",
            "Remove all local profiles, environments and data",
            None,
            true,
        ),
    ];
    let action_rows: Vec<ListRow> = actions
        .iter()
        .enumerate()
        .map(|(idx, (label, desc, shortcut, danger))| {
            let selected = idx == app.system_selected;
            let style = if selected {
                list_selected_style(p)
            } else if *danger {
                Style::default().fg(p.error)
            } else {
                Style::default().fg(p.list_main_text)
            };
            let mut row = ListRow::new(*label, style)
                .secondary(*desc, Style::default().fg(p.list_secondary_text))
                .selected_style(list_selected_style(p));
            if let Some(ch) = shortcut {
                row = row.shortcut(*ch);
            }
            row
        })
        .collect();
    draw_list(
        buf,
        right_area,
        "Actions",
        if app.overlay.is_none() {
            p.focus
        } else {
            p.border
        },
        p.accent_bright,
        p,
        &action_rows,
        ListRenderState {
            offset: 0,
            selected: app.system_selected,
            focused: app.overlay.is_none(),
            show_shortcuts: true,
        },
    );
}

fn draw_help_page(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let width = area.width;
    let mut wrapped = Vec::new();
    for raw in HELP_TEXT.split('\n') {
        let heading = !raw.starts_with('-') && !raw.starts_with(' ') && raw.ends_with(':')
            || raw == "SLV TUI Help";
        let style = if heading {
            Style::default().fg(p.warning).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.text_primary)
        };
        if raw.is_empty() {
            wrapped.push((String::new(), style));
        } else {
            for line in wrap_text(raw, width.saturating_sub(1)) {
                wrapped.push((line, style));
            }
        }
    }
    let max_scroll = wrapped.len().saturating_sub(area.height as usize);
    let scroll = app.help_scroll.min(max_scroll);
    for (idx, (line, style)) in wrapped
        .iter()
        .skip(scroll)
        .take(area.height as usize)
        .enumerate()
    {
        put(buf, area.x, area.y + idx as u16, area.width, line, *style);
    }
}

fn draw_vault_form_page(buf: &mut Buffer, area: Rect, app: &App) {
    let p = &app.palette;
    let Some(form) = &app.vault_form else {
        return;
    };
    // Top config/options region fixed 9 rows.
    let top_h = 9u16.min(area.height.saturating_sub(6));
    let top = Rect::new(area.x, area.y, area.width, top_h);
    let config_w = ((area.width as u32 * 7) / 10) as u16;
    let config_area = Rect::new(top.x, top.y, config_w, top.height);
    let options_area = Rect::new(
        top.x + config_w,
        top.y,
        top.width.saturating_sub(config_w),
        top.height,
    );
    let config_fields = vec![
        FormField::text("Vault Name *", &form.name),
        FormField::text("File Name *", &form.file_name),
        FormField::text("K8s Namespace (optional)", &form.namespace),
    ];
    let config_focus = if form.focus == 0 {
        form.config_field
    } else {
        usize::MAX
    };
    draw_wizard_form(
        buf,
        config_area,
        "Vault Configuration",
        &config_fields,
        &[],
        config_focus,
        p,
        None,
        form.focus == 0 && app.overlay.is_none(),
    );
    let options_fields = vec![
        FormField::checkbox("Enable Hashing", !form.editing && form.hash)
            .disabled()
            .check_mark("✓"),
        FormField::checkbox("Quantum Safe", !form.editing && form.pq)
            .disabled()
            .check_mark("✓"),
    ];
    let options_title = if form.editing {
        "Options (Read-Only)"
    } else {
        "Options"
    };
    draw_wizard_form(
        buf,
        options_area,
        options_title,
        &options_fields,
        &[],
        if form.focus == 1 {
            form.option_field.min(1)
        } else {
            usize::MAX
        },
        p,
        None,
        form.focus == 1 && app.overlay.is_none(),
    );
    let access_y = top.y + top_h;
    let submit_h = 3u16.min(area.height.saturating_sub(top_h));
    let access_area = Rect::new(
        area.x,
        access_y,
        area.width,
        area.height.saturating_sub(top_h + submit_h),
    );
    let submit_area = Rect::new(area.x, access_y + access_area.height, area.width, submit_h);
    if access_area.height >= 6 {
        let row_h = 5u16.min(access_area.height);
        let top_row = Rect::new(access_area.x, access_area.y, access_area.width, row_h);
        let grant_w = ((access_area.width as u32 * 7) / 10) as u16;
        let grant_area = Rect::new(top_row.x, top_row.y, grant_w, top_row.height);
        let quick_area = Rect::new(
            top_row.x + grant_w,
            top_row.y,
            top_row.width.saturating_sub(grant_w),
            top_row.height,
        );
        let grant_title = if form.editing && !form.unlocked {
            "Grant Access (Locked - No Access)"
        } else {
            "Grant Access"
        };
        let grant_field =
            FormField::text("Public Key / Search String", &form.access_query).width(80);
        draw_wizard_form(
            buf,
            grant_area,
            grant_title,
            std::slice::from_ref(&grant_field),
            &[],
            if form.focus == 2 { 0 } else { usize::MAX },
            p,
            None,
            form.focus == 2 && app.overlay.is_none(),
        );
        let quick_title = if form.editing && !form.unlocked {
            "Quick Access (Locked - No Access)"
        } else {
            "Quick Access"
        };
        draw_panel(
            buf,
            quick_area,
            PanelStyle {
                title: quick_title,
                focused: false,
                border: if form.editing && !form.unlocked {
                    p.form_disabled_border
                } else {
                    p.border
                },
                title_color: p.accent_bright,
                title_align: Align::Left,
                background: p.background,
            },
        );
        let qi = inner(quick_area);
        if qi.width > 0 && qi.height > 0 {
            let half = qi.width / 2;
            let label_y = qi.y + 1;
            if label_y < qi.y + qi.height {
                put(
                    buf,
                    qi.x + 1,
                    label_y,
                    half.saturating_sub(1),
                    "Share with Self",
                    Style::default().fg(p.form_label),
                );
                put(
                    buf,
                    qi.x + half + 1,
                    label_y,
                    qi.width.saturating_sub(half + 1),
                    "Share with K8s",
                    Style::default().fg(p.form_label),
                );
            }
        }
        if form.focus == 2 && app.overlay.is_none() {
            // tview InputField renders its fixed 80-column field without
            // clipping to the form border, so the focused Grant Access input
            // visibly overlays the adjacent Quick Access panel.
            draw_wizard_form(
                buf,
                grant_area,
                grant_title,
                std::slice::from_ref(&grant_field),
                &[],
                0,
                p,
                None,
                true,
            );
        }
        let lists_y = top_row.y + row_h;
        if access_area.y + access_area.height > lists_y {
            let lists_h = access_area.y + access_area.height - lists_y;
            let half = access_area.width / 2;
            let search_area = Rect::new(access_area.x, lists_y, half, lists_h);
            let granted_area = Rect::new(
                access_area.x + half,
                lists_y,
                access_area.width.saturating_sub(half),
                lists_h,
            );
            let search_rows: Vec<ListRow> = if form.search_results.is_empty() {
                vec![
                    ListRow::new("", Style::default().fg(p.list_main_text))
                        .secondary("", Style::default().fg(p.list_secondary_text))
                        .selected_style(list_selected_style(p)),
                ]
            } else {
                form.search_results
                    .iter()
                    .enumerate()
                    .map(|(idx, row)| {
                        let selected = idx == form.search_selected;
                        let style = if selected {
                            list_selected_style(p)
                        } else {
                            Style::default().fg(p.list_main_text)
                        };
                        ListRow::new(row.label.clone(), style)
                            .secondary(
                                row.secondary.clone(),
                                Style::default().fg(p.list_secondary_text),
                            )
                            .selected_style(list_selected_style(p))
                    })
                    .collect()
            };
            let search_title = if form.editing && !form.unlocked {
                "Environment Results (Locked - No Access)"
            } else {
                "Environment Results From Profile"
            };
            draw_list(
                buf,
                search_area,
                search_title,
                if form.focus == 5 { p.focus } else { p.border },
                p.accent_bright,
                p,
                &search_rows,
                ListRenderState {
                    offset: 0,
                    selected: form.search_selected,
                    focused: form.focus == 5,
                    show_shortcuts: false,
                },
            );
            let granted_rows: Vec<ListRow> = if form.granted.is_empty() {
                vec![
                    ListRow::new(
                        "📝 No access granted yet",
                        Style::default().fg(p.list_main_text),
                    )
                    .secondary(
                        "Add public keys or environments to grant access",
                        Style::default().fg(p.list_secondary_text),
                    )
                    .selected_style(list_selected_style(p)),
                ]
            } else {
                form.granted
                    .iter()
                    .enumerate()
                    .map(|(idx, env)| {
                        let selected = idx == form.granted_selected;
                        let style = if selected {
                            list_selected_style(p)
                        } else {
                            Style::default().fg(p.list_main_text)
                        };
                        let icon = if env.env_type == slv_core::environments::SERVICE {
                            "💻"
                        } else if env.env_type == slv_core::environments::USER {
                            "👤"
                        } else {
                            "🌍"
                        };
                        let key_label = if form.editing { "Public Key" } else { "PK" };
                        let name = if env.name.is_empty() {
                            "Unknown"
                        } else {
                            &env.name
                        };
                        let email = if env.email.is_empty() {
                            "Unknown"
                        } else {
                            &env.email
                        };
                        ListRow::new(format!("{icon} {name}"), style)
                            .secondary(
                                format!("Email: {email} | {key_label}: {}", env.public_key),
                                Style::default().fg(p.list_secondary_text),
                            )
                            .selected_style(list_selected_style(p))
                    })
                    .collect()
            };
            let granted_title = if form.editing && !form.unlocked {
                "Environments With Access (Locked - No Access)"
            } else {
                "Environments With Access"
            };
            draw_list(
                buf,
                granted_area,
                granted_title,
                if form.focus == 6 { p.focus } else { p.border },
                p.accent_bright,
                p,
                &granted_rows,
                ListRenderState {
                    offset: 0,
                    selected: form.granted_selected,
                    focused: form.focus == 6,
                    show_shortcuts: false,
                },
            );
        }
    }
    let label = if form.editing {
        "Edit Vault"
    } else {
        "Create Vault"
    };
    let selected_button = form.focus == 7;
    let w = 20u16;
    let button_x = submit_area.x + submit_area.width.saturating_sub(w) / 2;
    let button_y = submit_area.y;
    let area_btn = Rect::new(button_x, button_y, w, 3.min(submit_area.height));
    draw_panel(
        buf,
        area_btn,
        PanelStyle {
            title: "",
            focused: selected_button,
            border: p.accent,
            title_color: p.accent_bright,
            title_align: Align::Center,
            background: p.background,
        },
    );
    let bi = inner(area_btn);
    let style = if selected_button {
        Style::default()
            .fg(p.background)
            .bg(p.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(p.text_primary)
    };
    put_aligned(buf, bi.x, bi.y, bi.width, label, Align::Center, style);
}

fn draw_overlay(buf: &mut Buffer, area: Rect, full_area: Rect, app: &App) {
    let p = &app.palette;
    match app.overlay.as_ref() {
        Some(Overlay::Error(message)) => {
            draw_message_modal(
                buf,
                full_area,
                p,
                " Error ",
                &format!("Error: {message}\n\nEsc / Enter: Close"),
                &["OK"],
                p.error,
                p.error,
            );
        }
        Some(Overlay::Info(message)) => {
            draw_message_modal(
                buf,
                full_area,
                p,
                " Information ",
                &format!("{message}\n\nEsc / Enter: Close"),
                &["OK"],
                p.border,
                p.accent_bright,
            );
        }
        Some(Overlay::Confirm(confirm)) => {
            let title = if confirm.danger {
                " Confirm Destructive Action "
            } else {
                " Confirm "
            };
            let border = if confirm.danger { p.error } else { p.warning };
            let title_color = if confirm.danger { p.error } else { p.warning };
            draw_confirm_modal(buf, full_area, p, title, confirm, border, title_color);
        }
        Some(Overlay::Form(form)) => draw_form_modal(buf, area, p, form, app.is_revealed()),
        Some(Overlay::Text(modal)) => draw_text_modal(buf, area, p, modal, app.is_revealed()),
        Some(Overlay::Details(modal)) => draw_details_modal(buf, area, p, modal, app.is_revealed()),
        Some(Overlay::ActionMenu(menu)) => draw_action_menu(buf, area, p, menu),
        None => {}
    }
}

fn flex_split(total: u16, weights: &[u16]) -> Vec<u16> {
    if weights.is_empty() {
        return Vec::new();
    }
    let mut remaining = total;
    let mut remaining_weight: u32 = weights.iter().map(|&w| w as u32).sum();
    let mut out = Vec::with_capacity(weights.len());
    for (idx, &weight) in weights.iter().enumerate() {
        if idx + 1 == weights.len() {
            out.push(remaining);
            break;
        }
        let share = (remaining as u32 * weight as u32)
            .checked_div(remaining_weight)
            .unwrap_or(0) as u16;
        out.push(share);
        remaining = remaining.saturating_sub(share);
        remaining_weight = remaining_weight.saturating_sub(weight as u32);
    }
    out
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width).max(4);
    let h = height.min(area.height).max(3);
    Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    )
}

#[allow(clippy::too_many_arguments)]
fn button_row(
    buf: &mut Buffer,
    y: u16,
    x: u16,
    width: u16,
    buttons: &[String],
    selected: usize,
    palette: &Palette,
    danger_selected: bool,
) {
    let total_w: u16 = buttons
        .iter()
        .map(|b| UnicodeWidthStr::width(b.as_str()) as u16 + 4 + 2)
        .sum::<u16>()
        .saturating_sub(2);
    let mut bx = x + width.saturating_sub(total_w) / 2;
    for (idx, label) in buttons.iter().enumerate() {
        let focused = idx == selected;
        let (text, style) = if focused {
            (
                format!("  {label}  "),
                Style::default()
                    .fg(palette.background_dark)
                    .bg(palette.text_primary),
            )
        } else {
            let _ = danger_selected;
            (
                format!("  {label}  "),
                Style::default()
                    .fg(palette.text_primary)
                    .bg(palette.background),
            )
        };
        let w = UnicodeWidthStr::width(text.as_str()) as u16;
        put(
            buf,
            bx,
            y,
            width.saturating_sub(bx.saturating_sub(x)),
            &text,
            style,
        );
        bx += w + 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_message_modal(
    buf: &mut Buffer,
    area: Rect,
    p: &Palette,
    title: &str,
    text: &str,
    buttons: &[&str],
    border: Color,
    title_color: Color,
) {
    let buttons_width: u16 = buttons
        .iter()
        .map(|b| UnicodeWidthStr::width(*b) as u16 + 4 + 1)
        .sum::<u16>()
        .saturating_sub(1);
    let inner_width = (area.width / 3)
        .max(buttons_width)
        .min(area.width.saturating_sub(4));
    let lines = wrap_text(text, inner_width.max(1));
    let height = (lines.len() as u16 + 6).min(area.height.saturating_sub(2));
    let popup = centered_rect(area, inner_width + 4, height);
    draw_panel(
        buf,
        popup,
        PanelStyle {
            title,
            focused: true,
            border,
            title_color,
            title_align: Align::Center,
            background: p.background_dark,
        },
    );
    let pi = inner(popup);
    let content = Rect::new(
        pi.x + 1,
        pi.y + 1,
        pi.width.saturating_sub(2),
        pi.height.saturating_sub(2),
    );
    if content.width == 0 || content.height == 0 {
        return;
    }
    for (idx, line) in lines.iter().enumerate() {
        if idx as u16 >= content.height.saturating_sub(2) {
            break;
        }
        put_aligned(
            buf,
            content.x,
            content.y + idx as u16,
            content.width,
            line,
            Align::Center,
            Style::default().fg(p.text_primary).bg(p.background_dark),
        );
    }
    let labels: Vec<String> = buttons.iter().map(|s| s.to_string()).collect();
    let y = content.y + content.height.saturating_sub(1);
    button_row(buf, y, content.x, content.width, &labels, 0, p, false);
}

fn draw_confirm_modal(
    buf: &mut Buffer,
    area: Rect,
    p: &Palette,
    title: &str,
    confirm: &crate::app::ConfirmModal,
    border: Color,
    title_color: Color,
) {
    let buttons_width: u16 = confirm
        .buttons
        .iter()
        .map(|b| UnicodeWidthStr::width(b.as_str()) as u16 + 4 + 2)
        .sum::<u16>()
        .saturating_sub(2);
    let inner_width = (area.width / 3)
        .max(buttons_width)
        .min(area.width.saturating_sub(4));
    let full_text = format!(
        "{}\n\nEsc: Cancel · Tab: Switch buttons · Enter: Select",
        confirm.message
    );
    let lines = wrap_text(&full_text, inner_width.max(1));
    let height = (lines.len() as u16 + 6).min(area.height.saturating_sub(2));
    let popup = centered_rect(area, inner_width + 4, height);
    draw_panel(
        buf,
        popup,
        PanelStyle {
            title,
            focused: true,
            border,
            title_color,
            title_align: Align::Center,
            background: p.background_dark,
        },
    );
    let pi = inner(popup);
    let content = Rect::new(
        pi.x + 1,
        pi.y + 1,
        pi.width.saturating_sub(2),
        pi.height.saturating_sub(2),
    );
    if content.width == 0 || content.height == 0 {
        return;
    }
    for (idx, line) in lines.iter().enumerate() {
        if idx as u16 >= content.height.saturating_sub(1) {
            break;
        }
        put_aligned(
            buf,
            content.x,
            content.y + idx as u16,
            content.width,
            line,
            Align::Center,
            Style::default().fg(p.text_primary).bg(p.background_dark),
        );
    }
    let y = content.y + content.height.saturating_sub(1);
    button_row(
        buf,
        y,
        content.x,
        content.width,
        &confirm.buttons,
        confirm.selected,
        p,
        confirm.danger,
    );
}

/// The room a form takes with its border, its padding and its buttons.
fn form_size(fields: &[FormField]) -> (u16, u16) {
    let label = fields
        .iter()
        .map(|field| UnicodeWidthStr::width(field.label.as_str()) as u16)
        .max()
        .unwrap_or(0);
    let value = fields
        .iter()
        .map(|field| match field.kind {
            FieldKind::Checkbox => 1,
            _ => field.field_width,
        })
        .max()
        .unwrap_or(0);
    let rows: u16 = fields.iter().map(|field| field_height(field) + 1).sum();
    (label + 1 + value + 4, rows + 1 + 4)
}

fn field_height(field: &FormField) -> u16 {
    match field.kind {
        FieldKind::TextArea => 5,
        _ => 1,
    }
}

fn draw_form_modal(buf: &mut Buffer, area: Rect, p: &Palette, form: &FormModal, revealed: bool) {
    let (needed_width, needed_height) = form_size(&form.fields);
    let width = (area.width / 3)
        .max(needed_width)
        .min(area.width.saturating_sub(2));
    let height = (area.height / 2)
        .saturating_sub(1)
        .max(needed_height)
        .min(area.height.saturating_sub(2));
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        // One row stays free below for the keys.
        area.y + (area.height / 4).min(area.height.saturating_sub(height + 1)),
        width,
        height,
    );
    let buttons: Vec<&str> = form.buttons.iter().map(String::as_str).collect();
    let fields: Vec<FormField> = form.fields.iter().map(|f| f.on_screen(revealed)).collect();
    let title = format!(" {} ", form.title);
    draw_go_form(
        buf,
        popup,
        &title,
        Align::Center,
        &fields,
        &buttons,
        form.focus,
        p,
        None,
        true,
    );
    let hint = match (fields.iter().any(|field| field.secret), revealed) {
        (true, false) => "Ctrl+X Show  Ctrl+S Save  Esc Cancel",
        (true, true) => "Ctrl+X Hide  Ctrl+S Save  Esc Cancel",
        _ => "Tab Next field  Enter Next/Activate  Ctrl+S Save  Esc Cancel",
    };
    if popup.y + popup.height < area.y + area.height {
        let hint_y = popup.y + popup.height;
        fill(
            buf,
            Rect::new(popup.x, hint_y, popup.width, 1),
            Style::default().bg(p.background),
        );
        let wrapped = wrap_text(hint, popup.width);
        if let Some(first) = wrapped.first() {
            put(
                buf,
                popup.x + 1,
                hint_y,
                popup.width.saturating_sub(1),
                first,
                Style::default().fg(p.text_muted),
            );
        }
    }
}

fn draw_text_modal(
    buf: &mut Buffer,
    area: Rect,
    p: &Palette,
    modal: &crate::app::TextModal,
    revealed: bool,
) {
    let hsplit = flex_split(area.width, &[1, 4, 1]);
    let vsplit = flex_split(area.height, &[1, 4, 1]);
    let width = hsplit.get(1).copied().unwrap_or(area.width).max(20);
    let x = area.x + hsplit.first().copied().unwrap_or(0);
    let middle_h = vsplit.get(1).copied().unwrap_or(area.height).max(5);
    let middle_y = area.y + vsplit.first().copied().unwrap_or(0);
    let height = middle_h.saturating_sub(2).max(3);
    let text_area = Rect::new(x, middle_y, width, height);
    let hint_y = text_area.y + text_area.height;
    let button_y = hint_y + 1;
    let title = format!(" {} ", modal.title);
    draw_panel(
        buf,
        text_area,
        PanelStyle {
            title: &title,
            focused: true,
            border: p.border,
            title_color: p.accent_bright,
            title_align: Align::Center,
            background: p.background,
        },
    );
    let ti = inner(text_area);
    if ti.width > 0 && ti.height > 0 {
        let text = match &modal.concealed {
            Some(concealed) if !revealed => concealed,
            _ => &modal.text,
        };
        let wrapped: Vec<String> = text
            .split('\n')
            .flat_map(|line| wrap_text(line, ti.width))
            .collect();
        for (idx, line) in wrapped
            .iter()
            .skip(
                modal
                    .scroll
                    .min(wrapped.len().saturating_sub(ti.height as usize)),
            )
            .take(ti.height as usize)
            .enumerate()
        {
            put(
                buf,
                ti.x,
                ti.y + idx as u16,
                ti.width,
                line,
                Style::default().fg(p.text_primary),
            );
        }
    }
    let hint = match (&modal.concealed, revealed) {
        (Some(_), false) => "x Show secrets  c Copy  Esc Close  Tab Switch  ↑↓/PgUp/PgDn Scroll",
        (Some(_), true) => "x Hide secrets  c Copy  Esc Close  Tab Switch  ↑↓/PgUp/PgDn Scroll",
        _ => "Esc Close  Tab Switch  c Copy  ↑↓/PgUp/PgDn Scroll",
    };
    let row_bg = Style::default().bg(p.background);
    fill(buf, Rect::new(x, hint_y, width, 1), row_bg);
    put_aligned(
        buf,
        x,
        hint_y,
        width,
        hint,
        Align::Center,
        Style::default().fg(p.accent_bright),
    );
    // Close button: width 12 centered in the modal content width.
    let btn_x = x + width.saturating_sub(12) / 2;
    fill(buf, Rect::new(btn_x, button_y, 12, 1), row_bg);
    let close_style = if modal.focus_close {
        Style::default()
            .fg(p.text_primary)
            .bg(p.accent_bright)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(p.text_primary).bg(p.accent)
    };
    put_aligned(
        buf,
        btn_x,
        button_y,
        12,
        "Close",
        Align::Center,
        close_style,
    );
}

fn draw_details_modal(
    buf: &mut Buffer,
    area: Rect,
    p: &Palette,
    modal: &crate::app::DetailsModal,
    revealed: bool,
) {
    let vsplit = flex_split(area.height, &[1, 3, 1]);
    let top = vsplit.first().copied().unwrap_or(0);
    let height = vsplit.get(1).copied().unwrap_or(area.height).max(5);
    let width = 80u16.min(area.width.saturating_sub(2)).max(20);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let popup = Rect::new(x, area.y + top, width, height);
    let title = format!(" {} ", modal.title);
    draw_panel(
        buf,
        popup,
        PanelStyle {
            title: &title,
            focused: true,
            border: p.accent,
            title_color: p.accent_bright,
            title_align: Align::Center,
            background: p.background,
        },
    );
    let pi = inner(popup);
    if pi.width == 0 || pi.height == 0 {
        return;
    }
    let mut row = pi.y;
    for line in &modal.lines {
        if row >= pi.y + pi.height.saturating_sub(1) {
            break;
        }
        put(
            buf,
            pi.x,
            row,
            pi.width,
            line,
            Style::default().fg(p.text_primary),
        );
        row += 1;
    }
    let button_y = pi.y + pi.height.saturating_sub(1);
    let value_area = Rect::new(pi.x, row, pi.width, button_y.saturating_sub(row));
    if value_area.height >= 2 {
        draw_panel(
            buf,
            value_area,
            PanelStyle {
                title: match (modal.secret, revealed) {
                    (true, false) => " x Show  c Copy ",
                    (true, true) => " x Hide  c Copy ",
                    _ => "",
                },
                focused: modal.focus_value,
                border: p.border,
                title_color: p.accent_bright,
                title_align: Align::Left,
                background: p.background_dark,
            },
        );
        let vi = inner(value_area);
        if vi.width > 0 && vi.height > 0 {
            let value = if modal.secret && !revealed {
                CONCEALED
            } else {
                &modal.value
            };
            let wrapped: Vec<String> = value
                .split('\n')
                .flat_map(|line| wrap_text(line, vi.width))
                .collect();
            for (idx, line) in wrapped
                .iter()
                .skip(
                    modal
                        .scroll
                        .min(wrapped.len().saturating_sub(vi.height as usize)),
                )
                .take(vi.height as usize)
                .enumerate()
            {
                put(
                    buf,
                    vi.x,
                    vi.y + idx as u16,
                    vi.width,
                    line,
                    Style::default().fg(p.text_primary),
                );
            }
        }
    }
    // Close button spans the content width; its label is centered.
    let style = if !modal.focus_value {
        Style::default()
            .fg(p.text_primary)
            .bg(p.accent_bright)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(p.text_primary).bg(p.accent)
    };
    fill(buf, Rect::new(pi.x, button_y, pi.width, 1), style);
    put_aligned(buf, pi.x, button_y, pi.width, "Close", Align::Center, style);
}

fn draw_action_menu(buf: &mut Buffer, area: Rect, p: &Palette, menu: &crate::app::ActionMenu) {
    let hsplit = flex_split(area.width, &[1, 3, 1]);
    let vsplit = flex_split(area.height, &[1, 4, 1]);
    let width = hsplit.get(1).copied().unwrap_or(area.width).max(30);
    let x = area.x + hsplit.first().copied().unwrap_or(0);
    let middle_h = vsplit.get(1).copied().unwrap_or(area.height).max(6);
    let y = area.y + vsplit.first().copied().unwrap_or(0);
    let list_area = Rect::new(x, y, width, middle_h.saturating_sub(1));
    let rows: Vec<ListRow> = menu
        .items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let selected = idx == menu.selected;
            let style = if selected {
                list_selected_style(p)
            } else if item.danger {
                Style::default().fg(p.error)
            } else {
                Style::default().fg(p.list_main_text)
            };
            ListRow::new(item.label.clone(), style)
                .secondary(
                    item.description.clone(),
                    Style::default().fg(p.list_secondary_text),
                )
                .selected_style(list_selected_style(p))
        })
        .collect();
    let title = format!(" {} ", menu.title);
    draw_list(
        buf,
        list_area,
        &title,
        p.accent,
        p.accent_bright,
        p,
        &rows,
        ListRenderState {
            offset: 0,
            selected: menu.selected,
            focused: true,
            show_shortcuts: false,
        },
    );
    let hint = "↑↓ Navigate  Enter Select  Esc Close";
    put_aligned(
        buf,
        x,
        y + middle_h.saturating_sub(1),
        width,
        hint,
        Align::Center,
        Style::default().fg(p.accent_bright),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_at_formats_valid_timestamp() {
        let formatted = format_built_at("2026-12-21T00:00:00Z");
        assert!(!formatted.is_empty());
        assert!(formatted.contains("2026"));
    }

    #[test]
    fn built_at_handles_empty_timestamp() {
        assert!(format_built_at("").is_empty());
    }
}
