//! SLV character-art logo with two-tone reveal and shimmer animations.

use crate::theme::{Palette, blend};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

pub const ART: &str = " ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓  \n▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓\n ▓▓▓▓▓▓▓▓▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒\n   ▓▓▓▓▓▓▓▓▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒  \n    ▓▓▓▓▓▓▓▓▓▓▓   ░░░░░▒▒▒▒▒   \n      ▓▓▓▓▓▓▓▓▓▓ ░░░░░▒▒▒▒     \n       ▓▓▓▓▓▓▓▓▓▓░░░▒▒▒▒       \n         ▓▓▓▓▓▓▓▓▓▓▒▒▒▒        \n           ▓▓▓▓▓▓▓▓▓▓          \n         ░░░░░▓▓▓▓▓▓▓▓▓        \n        ░░░░░▒▒▒▓▓▓▓▓▓▓▓       \n      ░░░░░░▒▒▒  ▓▓▓▓▓▓▓▓▓     \n    ░░░░░░▒▒▒▒    ▓▓▓▓▓▓▓▓▓▓   \n   ░░░░░░▒▒▒▒▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓  \n ░░░░░░▒▒▒▒▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓\n░░░░░▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒\n ░░░▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒   ";

const TONE_EMPTY: u8 = 0;
const TONE_ACCENT: u8 = 1;
const TONE_GRAY: u8 = 2;
const REVEAL_FRONT_WINDOW: f64 = 0.14;
const SHIMMER_BAND_WIDTH: f64 = 0.18;

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub ch: char,
    pub tone: u8,
    pub progress: f64,
}

#[derive(Clone, Debug)]
pub struct Grid {
    pub rows: usize,
    pub width: usize,
    pub cells: Vec<Vec<Cell>>,
}

impl Grid {
    pub fn parse(art: &str) -> Self {
        let lines: Vec<&str> = art.split('\n').collect();
        let width = lines
            .iter()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        let rows = lines.len();
        let max_row = (rows.saturating_sub(1)).max(1) as f64;
        let max_col = (width.saturating_sub(1)).max(1) as f64;
        let mut cells = Vec::with_capacity(rows);
        for (r, line) in lines.iter().enumerate() {
            let runes: Vec<char> = line.chars().collect();
            let row_norm = r as f64 / max_row;
            let mut row = Vec::with_capacity(width);
            for c in 0..width {
                if c >= runes.len() {
                    row.push(Cell {
                        ch: ' ',
                        tone: TONE_EMPTY,
                        progress: 0.0,
                    });
                    continue;
                }
                let ch = runes[c];
                let col_norm = c as f64 / max_col;
                let cell = match ch {
                    '▓' => Cell {
                        ch,
                        tone: TONE_ACCENT,
                        progress: 0.78 * col_norm + 0.22 * row_norm,
                    },
                    '░' | '▒' => Cell {
                        ch,
                        tone: TONE_GRAY,
                        progress: 0.78 * (1.0 - col_norm) + 0.22 * (1.0 - row_norm),
                    },
                    _ => Cell {
                        ch,
                        tone: TONE_EMPTY,
                        progress: 0.0,
                    },
                };
                row.push(cell);
            }
            cells.push(row);
        }
        Self { rows, width, cells }
    }

    fn palette_colors() -> LogoColors {
        if Palette::no_color_env() {
            LogoColors {
                accent: Color::Rgb(0xff, 0xff, 0xff),
                gray: Color::Rgb(0xa8, 0xad, 0xb0),
                front_accent: Color::Rgb(0xff, 0xff, 0xff),
                front_gray: Color::Rgb(0xff, 0xff, 0xff),
                shine_accent: Color::Rgb(0xff, 0xff, 0xff),
                shine_gray: Color::Rgb(0xff, 0xff, 0xff),
            }
        } else {
            LogoColors {
                accent: Color::Rgb(0x9d, 0x3a, 0x4f),
                gray: Color::Rgb(0x4f, 0x55, 0x59),
                front_accent: Color::Rgb(0xd9, 0x7b, 0x93),
                front_gray: Color::Rgb(0x8a, 0x92, 0x97),
                shine_accent: Color::Rgb(0xe8, 0xa2, 0xb2),
                shine_gray: Color::Rgb(0x9a, 0xa3, 0xa8),
            }
        }
    }

    fn render_lines(
        &self,
        style_for: impl Fn(usize, usize, Cell) -> (char, Option<Color>),
    ) -> Vec<Line<'static>> {
        let mut lines = Vec::with_capacity(self.rows);
        for (r, row) in self.cells.iter().enumerate() {
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut current: Option<Color> = None;
            let mut text = String::new();
            for (c, &cell) in row.iter().enumerate() {
                let (ch, color) = style_for(r, c, cell);
                if color != current && !text.is_empty() {
                    spans.push(Span::styled(
                        std::mem::take(&mut text),
                        Style::default().fg(current.unwrap_or(Color::Reset)),
                    ));
                }
                current = color;
                text.push(ch);
            }
            if !text.is_empty() {
                spans.push(Span::styled(
                    text,
                    match current {
                        Some(color) => Style::default().fg(color),
                        None => Style::default(),
                    },
                ));
            }
            lines.push(Line::from(spans));
        }
        lines
    }

    pub fn final_lines(&self) -> Vec<Line<'static>> {
        let colors = Self::palette_colors();
        self.render_lines(|_, _, cell| match cell.tone {
            TONE_ACCENT => (cell.ch, Some(colors.accent)),
            TONE_GRAY => (cell.ch, Some(colors.gray)),
            _ => (if cell.ch == '\0' { ' ' } else { cell.ch }, None),
        })
    }

    pub fn reveal_lines(&self, progress: f64) -> Vec<Line<'static>> {
        let colors = Self::palette_colors();
        self.render_lines(|_, _, cell| {
            if cell.tone == TONE_EMPTY || cell.progress > progress {
                return (' ', None);
            }
            let hot = progress < 1.0 && progress - cell.progress < REVEAL_FRONT_WINDOW;
            match cell.tone {
                TONE_ACCENT => (
                    cell.ch,
                    Some(if hot {
                        colors.front_accent
                    } else {
                        colors.accent
                    }),
                ),
                TONE_GRAY => (
                    cell.ch,
                    Some(if hot { colors.front_gray } else { colors.gray }),
                ),
                _ => (' ', None),
            }
        })
    }

    pub fn shimmer_lines(&self, center: f64) -> Vec<Line<'static>> {
        let colors = Self::palette_colors();
        let max_row = (self.rows.saturating_sub(1)).max(1) as f64;
        let max_col = (self.width.saturating_sub(1)).max(1) as f64;
        self.render_lines(|r, c, cell| {
            if cell.tone == TONE_EMPTY {
                return (if cell.ch == '\0' { ' ' } else { cell.ch }, None);
            }
            let coord = 0.78 * (c as f64 / max_col) + 0.22 * (r as f64 / max_row);
            let (base, shine) = if cell.tone == TONE_GRAY {
                (colors.gray, colors.shine_gray)
            } else {
                (colors.accent, colors.shine_accent)
            };
            let dist = (coord - center).abs();
            if dist < SHIMMER_BAND_WIDTH {
                let mut strength = 1.0 - dist / SHIMMER_BAND_WIDTH;
                strength = strength * strength * 0.85;
                (cell.ch, Some(blend(base, shine, strength)))
            } else {
                (cell.ch, Some(base))
            }
        })
    }
}

struct LogoColors {
    accent: Color,
    gray: Color,
    front_accent: Color,
    front_gray: Color,
    shine_accent: Color,
    shine_gray: Color,
}
