//! Panels, tables, lists and texts, drawn directly into the buffer of the screen.

use crate::theme::{Palette, list_selected_style};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Clears an area. Nothing of what was there shines through, such as the bold header of a table.
pub fn fill(buf: &mut Buffer, area: Rect, style: Style) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if x < buf.area.width && y < buf.area.height {
                let cell = buf.cell_mut((x, y)).expect("cell in bounds");
                cell.set_symbol(" ");
                cell.modifier = Modifier::empty();
                cell.set_style(style);
            }
        }
    }
}

pub fn put(buf: &mut Buffer, x: u16, y: u16, max_width: u16, text: &str, style: Style) -> u16 {
    if y >= buf.area.height || x >= buf.area.width || max_width == 0 {
        return 0;
    }
    let max_width = max_width.min(buf.area.right().saturating_sub(x));
    let (nx, _) = buf.set_stringn(x, y, text, max_width as usize, style);
    nx.saturating_sub(x)
}

pub fn put_aligned(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    text: &str,
    align: Align,
    style: Style,
) -> u16 {
    let text_width = UnicodeWidthStr::width(text) as u16;
    let clipped = text_width.min(width);
    let start = match align {
        Align::Left => x,
        Align::Center => x + width / 2 - clipped / 2,
        Align::Right => x + width.saturating_sub(clipped),
    };
    put(
        buf,
        start,
        y,
        width.saturating_sub(start.saturating_sub(x)),
        text,
        style,
    )
}

pub fn truncate_to_width(text: &str, width: u16) -> String {
    let mut out = String::new();
    let mut used = 0u16;
    for ch in text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
        if used + w > width {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

pub fn wrap_text(text: &str, width: u16) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let width = width as usize;
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current: Vec<char> = Vec::new();
        let mut current_width = 0usize;
        let mut last_break: Option<usize> = None;
        for ch in raw.chars() {
            let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
            if current_width + cw > width && !current.is_empty() {
                if let Some(break_at) = last_break.filter(|&idx| idx > 0 && idx < current.len()) {
                    let line: String = current[..break_at].iter().collect();
                    lines.push(line);
                    current = current[break_at..].to_vec();
                    current_width = current
                        .iter()
                        .map(|c| UnicodeWidthChar::width(*c).unwrap_or(0))
                        .sum();
                    last_break = None;
                } else {
                    let line: String = current.iter().collect();
                    lines.push(line);
                    current.clear();
                    current_width = 0;
                    last_break = None;
                }
            }
            current.push(ch);
            current_width += cw;
            if matches!(ch, ' ' | '/' | '-') {
                last_break = Some(current.len());
            }
        }
        if !current.is_empty() {
            let line: String = current.iter().collect();
            lines.push(line);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub struct PanelStyle<'a> {
    pub title: &'a str,
    pub focused: bool,
    pub border: Color,
    pub title_color: Color,
    pub title_align: Align,
    pub background: Color,
}

pub fn draw_panel(buf: &mut Buffer, area: Rect, style: PanelStyle<'_>) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let bg = Style::default().bg(style.background);
    fill(buf, area, bg);
    if area.width < 2 || area.height < 2 {
        return;
    }
    let border_style = Style::default().fg(style.border).bg(style.background);
    let (h, v, tl, tr, bl, br) = if style.focused {
        ('═', '║', '╔', '╗', '╚', '╝')
    } else {
        ('─', '│', '┌', '┐', '└', '┘')
    };
    let top = area.y;
    let bottom = area.y + area.height - 1;
    let left = area.x;
    let right = area.x + area.width - 1;
    for x in left + 1..right {
        put(buf, x, top, 1, &h.to_string(), border_style);
        put(buf, x, bottom, 1, &h.to_string(), border_style);
    }
    for y in top + 1..bottom {
        put(buf, left, y, 1, &v.to_string(), border_style);
        put(buf, right, y, 1, &v.to_string(), border_style);
    }
    put(buf, left, top, 1, &tl.to_string(), border_style);
    put(buf, right, top, 1, &tr.to_string(), border_style);
    put(buf, left, bottom, 1, &bl.to_string(), border_style);
    put(buf, right, bottom, 1, &br.to_string(), border_style);
    if !style.title.is_empty() && area.width >= 4 {
        let title_style = Style::default().fg(style.title_color).bg(style.background);
        let inner_width = area.width - 2;
        let title_width = UnicodeWidthStr::width(style.title) as u16;
        if title_width <= inner_width {
            put_aligned(
                buf,
                left + 1,
                top,
                inner_width,
                style.title,
                style.title_align,
                title_style,
            );
        } else if style.title_align == Align::Center {
            // The end of a path says more than its start, so the start is cut off.
            let diff = title_width - inner_width;
            let mut to_chop = diff / 2;
            let mut chopped = String::new();
            for ch in style.title.chars() {
                let cw = UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
                if to_chop > 0 {
                    to_chop = to_chop.saturating_sub(cw);
                    continue;
                }
                chopped.push(ch);
            }
            put(buf, left + 1, top, inner_width, &chopped, title_style);
            put(buf, right.saturating_sub(1), top, 1, "…", title_style);
        } else {
            let truncated = truncate_to_width(style.title, inner_width.saturating_sub(1));
            put_aligned(
                buf,
                left + 1,
                top,
                inner_width,
                &truncated,
                style.title_align,
                title_style,
            );
            let ellipsis_x = match style.title_align {
                Align::Right => left + 1,
                _ => right.saturating_sub(1),
            };
            put(buf, ellipsis_x, top, 1, "…", title_style);
        }
    }
}

pub fn inner(area: Rect) -> Rect {
    if area.width <= 2 || area.height <= 2 {
        return Rect::new(area.x, area.y, 0, 0);
    }
    Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 2)
}

#[derive(Clone, Debug)]
pub struct ListRow {
    pub main: String,
    pub secondary: Option<String>,
    pub shortcut: Option<char>,
    pub style: Style,
    pub selected_style: Option<Style>,
    pub secondary_style: Option<Style>,
}

impl ListRow {
    pub fn new(main: impl Into<String>, style: Style) -> Self {
        Self {
            main: main.into(),
            secondary: None,
            shortcut: None,
            style,
            selected_style: None,
            secondary_style: None,
        }
    }

    pub fn secondary(mut self, text: impl Into<String>, style: Style) -> Self {
        self.secondary = Some(text.into());
        self.secondary_style = Some(style);
        self
    }

    pub fn shortcut(mut self, shortcut: char) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    pub fn selected_style(mut self, style: Style) -> Self {
        self.selected_style = Some(style);
        self
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ListRenderState {
    pub offset: usize,
    pub selected: usize,
    pub focused: bool,
    pub show_shortcuts: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn draw_list(
    buf: &mut Buffer,
    area: Rect,
    title: &str,
    border_color: Color,
    title_color: Color,
    palette: &Palette,
    rows: &[ListRow],
    state: ListRenderState,
) {
    draw_panel(
        buf,
        area,
        PanelStyle {
            title,
            focused: state.focused,
            border: border_color,
            title_color,
            title_align: Align::Left,
            background: palette.background,
        },
    );
    let inner = inner(area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    draw_list_plain(buf, inner, palette, rows, state);
}

pub fn draw_list_plain(
    buf: &mut Buffer,
    area: Rect,
    palette: &Palette,
    rows: &[ListRow],
    state: ListRenderState,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let show_shortcuts = state.show_shortcuts || rows.iter().any(|r| r.shortcut.is_some());
    let mut x = area.x;
    let mut width = area.width;
    if show_shortcuts {
        x = x.saturating_add(4);
        width = width.saturating_sub(4);
    }
    let selected = state.selected.min(rows.len().saturating_sub(1));
    let mut y = area.y;
    let row_height = 2u16;
    let visible_rows = (area.height / row_height) as usize;
    let offset = if rows.is_empty() {
        0
    } else if selected < state.offset {
        selected
    } else if state.offset + (visible_rows.saturating_sub(1)) < selected {
        selected.saturating_sub(visible_rows.saturating_sub(1))
    } else {
        state.offset
    };
    let bottom = area.y + area.height;
    for (idx, row) in rows.iter().enumerate().skip(offset) {
        if y >= bottom {
            break;
        }
        if show_shortcuts && let Some(shortcut) = row.shortcut {
            let text = format!("({shortcut})");
            let sw = UnicodeWidthStr::width(text.as_str()) as u16;
            let sx = area.x.saturating_add(4).saturating_sub(sw + 1);
            put(
                buf,
                sx,
                y,
                sw,
                &text,
                Style::default().fg(palette.accent_bright),
            );
        }
        let is_selected = idx == selected;
        let base_style = if is_selected {
            row.selected_style
                .unwrap_or_else(|| list_selected_style(palette))
        } else {
            row.style
        };
        put(buf, x, y, width, &row.main, base_style);
        y += 1;
        if y >= bottom {
            break;
        }
        let secondary = row.secondary.as_deref().unwrap_or("");
        let sec_style = row
            .secondary_style
            .unwrap_or_else(|| Style::default().fg(palette.list_secondary_text));
        put(buf, x, y, width, secondary, sec_style);
        y += 1;
    }
}

#[derive(Clone, Debug)]
pub struct TableCell {
    pub text: String,
    pub style: Style,
}

impl TableCell {
    pub fn new(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TableSpec {
    pub headers: Vec<TableCell>,
    pub rows: Vec<Vec<TableCell>>,
    pub max_widths: Vec<u16>,
    pub expand_last: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn draw_table(
    buf: &mut Buffer,
    area: Rect,
    title: &str,
    border_color: Color,
    title_color: Color,
    palette: &Palette,
    table: &TableSpec,
    selected_row: usize,
    focused: bool,
) {
    draw_panel(
        buf,
        area,
        PanelStyle {
            title,
            focused,
            border: border_color,
            title_color,
            title_align: Align::Left,
            background: palette.background,
        },
    );
    let inner_area = inner(area);
    if inner_area.width == 0 || inner_area.height == 0 {
        return;
    }
    let cols = table
        .headers
        .len()
        .max(table.rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 {
        return;
    }
    let has_header = !table.headers.is_empty();
    let header_h = if has_header { 1u16 } else { 0u16 };
    let visible_data_rows = inner_area.height.saturating_sub(header_h) as usize;
    let selected_idx = selected_row.saturating_sub(1);
    let mut offset = 0usize;
    if visible_data_rows > 0
        && table.rows.len() > visible_data_rows
        && selected_idx >= visible_data_rows
    {
        offset = selected_idx + 1 - visible_data_rows;
    }
    let end_row = (offset + visible_data_rows).min(table.rows.len());
    let mut widths = vec![0u16; cols];
    for (c, width) in widths.iter_mut().enumerate() {
        let mut max_w = table
            .headers
            .get(c)
            .map(|cell| UnicodeWidthStr::width(cell.text.as_str()) as u16)
            .unwrap_or(0);
        for row in table.rows.iter().take(end_row).skip(offset) {
            if let Some(cell) = row.get(c) {
                max_w = max_w.max(UnicodeWidthStr::width(cell.text.as_str()) as u16);
            }
        }
        let cap = table.max_widths.get(c).copied().unwrap_or(0);
        if cap > 0 {
            max_w = max_w.min(cap);
        }
        *width = max_w;
    }
    let separator = 1u16;
    let needed: u16 = widths.iter().sum::<u16>() + separator * (cols.saturating_sub(1) as u16);
    if needed < inner_area.width {
        let extra = inner_area.width - needed;
        let _ = table.expand_last;
        widths[cols - 1] += extra;
    } else if needed > inner_area.width {
        let mut remaining = inner_area.width;
        for w in &mut widths {
            if remaining == 0 {
                *w = 0;
                continue;
            }
            let take = (*w).min(remaining);
            *w = take;
            remaining = remaining.saturating_sub(take.saturating_add(separator));
        }
    }
    let selected_style = Style::default()
        .fg(palette.text_primary)
        .bg(palette.selection)
        .add_modifier(Modifier::BOLD);
    let mut y = inner_area.y;
    let bottom = inner_area.y + inner_area.height;
    if has_header {
        let mut x = inner_area.x;
        for (c, cell) in table.headers.iter().enumerate() {
            let w = widths[c];
            if x >= inner_area.x + inner_area.width {
                break;
            }
            draw_table_cell(buf, x, y, w, &cell.text, cell.style);
            x += w + separator;
        }
        y += 1;
        if y >= bottom {
            return;
        }
    }
    for (idx, row) in table.rows.iter().enumerate().skip(offset) {
        if y >= bottom || idx >= end_row {
            break;
        }
        let is_selected = idx + 1 == selected_row && focused;
        let mut x_pos = inner_area.x;
        for (c, &width) in widths.iter().enumerate() {
            let cell = row.get(c);
            let text = cell.map(|c| c.text.as_str()).unwrap_or("");
            let style = if is_selected {
                selected_style
            } else {
                cell.map(|c| c.style)
                    .unwrap_or_else(|| Style::default().fg(palette.text_primary))
            };
            draw_table_cell(buf, x_pos, y, width, text, style);
            x_pos = x_pos.saturating_add(width + separator);
            if x_pos >= inner_area.x + inner_area.width {
                break;
            }
        }
        y += 1;
    }
}

fn draw_table_cell(buf: &mut Buffer, x: u16, y: u16, width: u16, text: &str, style: Style) {
    if width == 0 {
        return;
    }
    let text_width = UnicodeWidthStr::width(text) as u16;
    if text_width > width {
        let ellipsis_style = style;
        if width > 1 {
            let truncated = truncate_to_width(text, width - 1);
            put(buf, x, y, width - 1, &truncated, style);
        }
        put(buf, x + width.saturating_sub(1), y, 1, "…", ellipsis_style);
    } else {
        put(buf, x, y, width, text, style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_shines_through_a_window() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, 3));
        let bold = Style::default().add_modifier(Modifier::BOLD);
        put(&mut buf, 0, 1, 20, "The header of a table", bold);
        fill(&mut buf, Rect::new(5, 0, 10, 3), Style::default());
        let is_bold = |x| buf[(x, 1)].modifier.contains(Modifier::BOLD);
        assert_eq!([4, 5, 14, 15].map(is_bold), [true, false, false, true]);
    }
}
