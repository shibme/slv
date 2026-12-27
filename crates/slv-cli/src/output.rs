//! What the user sees. Names and values may come from anybody, so none of them may control the
//! terminal: move the cursor, hide text or write into the clipboard.

use std::io::{ErrorKind, IsTerminal, Write};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Prints a message that may contain names from elsewhere.
macro_rules! say {
    () => { $crate::output::write_out(b"\n") };
    ($($text:tt)*) => {
        $crate::output::write_out(($crate::output::printable(&format!($($text)*)) + "\n").as_bytes())
    };
}
pub(crate) use say;

/// What a shell reports for a program that has lost its reader.
const EXIT_BROKEN_PIPE: i32 = 141;

/// Writes to stdout as it is. If the reader has gone, like `head` after its last line, SLV ends.
pub fn write_out(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::BrokenPipe => {
            std::process::exit(EXIT_BROKEN_PIPE);
        }
        Err(error) => {
            print_error(&format!("the output can't be written: {error}"));
            std::process::exit(1);
        }
    }
}

/// Everything that a script must not take for the result.
pub fn print_error(text: &str) {
    let _ = writeln!(std::io::stderr(), "{}", printable(text));
}

/// Characters that do something instead of being shown, or that reverse the text around them.
fn is_unsafe(ch: char) -> bool {
    ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn escape(text: &str, is_escaped: impl Fn(char) -> bool) -> String {
    let mut result = String::with_capacity(text.len());
    for ch in text.chars() {
        match is_escaped(ch) {
            true => result.extend(ch.escape_default()),
            false => result.push(ch),
        }
    }
    result
}

/// A text for one line, with every unsafe character written like `\u{1b}`.
pub fn one_line(text: &str) -> String {
    escape(text, is_unsafe)
}

/// The same for a text that may have several lines and tabs.
pub fn printable(text: &str) -> String {
    escape(text, |ch| is_unsafe(ch) && !matches!(ch, '\n' | '\t'))
}

/// Prints values. A script gets every byte as it is, but on a terminal, unsafe characters are
/// written in another way.
pub fn print_value(value: &[u8]) {
    match std::io::stdout().is_terminal() {
        true => write_out(value_for_terminal(value).as_bytes()),
        false => write_out(value),
    }
}

/// Prints the content of a file, and ends the last line if that is missing.
pub fn print_file(content: &[u8]) {
    print_value(content);
    if !content.ends_with(b"\n") {
        write_out(b"\n");
    }
}

fn value_for_terminal(value: &[u8]) -> String {
    printable(&String::from_utf8_lossy(value).replace("\r\n", "\n"))
}

pub fn colors_enabled() -> bool {
    let setting = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    use_colors(setting, std::io::stdout().is_terminal())
}

fn use_colors(setting: impl Fn(&str) -> Option<String>, is_terminal: bool) -> bool {
    if let Some(force) = setting("FORCE_COLOR")
        && force != "0"
        && !force.eq_ignore_ascii_case("false")
    {
        return true;
    }
    is_terminal
        && setting("NO_COLOR").is_none_or(|value| value == "0")
        && setting("TERM").is_none_or(|term| term != "dumb")
}

pub struct TableColumn {
    pub min_width: usize,
    pub max_width: Option<usize>,
    pub align_right: bool,
}

pub struct TableCell {
    text: String,
    red: bool,
}

impl TableCell {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            red: false,
        }
    }

    pub fn red(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            red: true,
        }
    }
}

fn wrap_line(text: &str, max_width: usize) -> Vec<String> {
    if text.width() <= max_width {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;
    for word in text.split_whitespace() {
        let word_len = word.width();
        if current_len > 0 && current_len + 1 + word_len <= max_width {
            current.push(' ');
            current.push_str(word);
            current_len += 1 + word_len;
            continue;
        }
        if !current.is_empty() {
            lines.push(std::mem::take(&mut current));
            current_len = 0;
        }
        for ch in word.chars() {
            let width = ch.width().unwrap_or(0);
            if current_len > 0 && current_len + width > max_width {
                lines.push(std::mem::take(&mut current));
                current_len = 0;
            }
            current.push(ch);
            current_len += width;
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

pub fn render_light_table(
    headers: &[&str],
    rows: &[Vec<TableCell>],
    columns: Option<&[TableColumn]>,
) -> String {
    render(headers, rows, columns, colors_enabled())
}

fn render(
    headers: &[&str],
    rows: &[Vec<TableCell>],
    columns: Option<&[TableColumn]>,
    colors: bool,
) -> String {
    let column = |idx| columns.and_then(|columns| columns.get(idx));
    let lines_of = |row: &Vec<TableCell>, idx: usize| -> Vec<String> {
        let text = row.get(idx).map_or("", |cell| &cell.text);
        let max_width = column(idx).and_then(|column| column.max_width);
        text.split('\n')
            .flat_map(|line| wrap_line(&one_line(line), max_width.unwrap_or(usize::MAX)))
            .collect()
    };
    let headers: Vec<String> = headers.iter().map(|header| header.to_uppercase()).collect();
    let cells: Vec<Vec<Vec<String>>> = rows
        .iter()
        .map(|row| (0..headers.len()).map(|idx| lines_of(row, idx)).collect())
        .collect();
    let widths = (0..headers.len()).map(|idx| {
        let lines = cells.iter().flat_map(|row| &row[idx]);
        let longest = lines.map(|line| line.width()).max().unwrap_or(0);
        let min_width = column(idx).map_or(0, |column| column.min_width);
        longest.max(headers[idx].width()).max(min_width)
    });
    let widths: Vec<usize> = widths.collect();

    let border = |left: &str, middle: &str, right: &str| {
        let segments: Vec<String> = widths.iter().map(|width| "─".repeat(width + 2)).collect();
        format!("{left}{}{right}\n", segments.join(middle))
    };
    let cell = |idx: usize, text: &str, color: Option<u8>| {
        let padding = " ".repeat(widths[idx] - text.width());
        let text = match color.filter(|_| colors) {
            Some(color) => format!("\x1b[{color}m{text}\x1b[0m"),
            None => text.to_string(),
        };
        match column(idx).is_some_and(|column| column.align_right) {
            true => format!(" {padding}{text} │"),
            false => format!(" {text}{padding} │"),
        }
    };
    const BOLD: u8 = 1;
    const RED: u8 = 31;

    let mut out = border("┌", "┬", "┐") + "│";
    for (idx, header) in headers.iter().enumerate() {
        out.push_str(&cell(idx, header, Some(BOLD)));
    }
    out.push('\n');
    out.push_str(&border("├", "┼", "┤"));
    for (row, lines) in rows.iter().zip(&cells) {
        let height = lines.iter().map(Vec::len).max().unwrap_or(0);
        for number in 0..height {
            out.push('│');
            for (idx, lines) in lines.iter().enumerate() {
                let text = lines.get(number).map_or("", String::as_str);
                let is_red = row.get(idx).is_some_and(|cell| cell.red);
                out.push_str(&cell(idx, text, is_red.then_some(RED)));
            }
            out.push('\n');
        }
    }
    out + &border("└", "┴", "┘")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_in_a_text_controls_the_terminal() {
        assert_eq!(one_line("a\x1b]52;c;x\x07b"), "a\\u{1b}]52;c;x\\u{7}b");
        assert_eq!(one_line("a\nb\tc\rd\u{9b}2J"), "a\\nb\\tc\\rd\\u{9b}2J");
        assert_eq!(one_line("a\u{202e}b\u{2066}"), "a\\u{202e}b\\u{2066}");
        assert_eq!(
            one_line("\u{fc}\u{1f511} \u{4e2d}"),
            "\u{fc}\u{1f511} \u{4e2d}"
        );
        assert_eq!(printable("a\n\tb\x1b\n"), "a\n\tb\\u{1b}\n");
        let value = b"-----BEGIN-----\r\nabc\tx\r\nevil\rgood\x1b[2J\xff";
        assert_eq!(
            value_for_terminal(value),
            "-----BEGIN-----\nabc\tx\nevil\\rgood\\u{1b}[2J\u{fffd}"
        );
    }

    #[test]
    fn colors_are_for_people() {
        let check = |settings: &'static [(&str, &str)], is_terminal| {
            let setting = |name: &str| {
                let found = settings.iter().find(|(known, _)| *known == name);
                found.map(|(_, value)| value.to_string())
            };
            use_colors(setting, is_terminal)
        };
        assert!(check(&[], true));
        assert!(!check(&[], false));
        assert!(!check(&[("NO_COLOR", "1")], true));
        assert!(!check(&[("TERM", "dumb")], true));
        assert!(check(&[("TERM", "xterm")], true));
        assert!(check(&[("FORCE_COLOR", "1"), ("NO_COLOR", "1")], false));
        assert!(!check(&[("FORCE_COLOR", "0")], false));
    }

    #[test]
    fn every_line_of_a_table_is_as_long_as_the_others() {
        let row = |texts: [&str; 2]| texts.map(TableCell::plain).into();
        let rows: [Vec<TableCell>; 3] = [
            row(["\u{79d8}\u{5bc6}", "one\ntwo\n\x1b[2J"]),
            row(["abc", "a much longer text that needs more lines"]),
            vec![TableCell::red("x")],
        ];
        let columns = [
            TableColumn {
                min_width: 6,
                max_width: None,
                align_right: true,
            },
            TableColumn {
                min_width: 0,
                max_width: Some(12),
                align_right: false,
            },
        ];
        let table = render(&["Name", "Value"], &rows, Some(&columns), false);
        assert_eq!(
            table,
            "┌────────┬─────────────┐\n\
             │   NAME │ VALUE       │\n\
             ├────────┼─────────────┤\n\
             │   \u{79d8}\u{5bc6} │ one         │\n\
             │        │ two         │\n\
             │        │ \\u{1b}[2J   │\n\
             │    abc │ a much      │\n\
             │        │ longer text │\n\
             │        │ that needs  │\n\
             │        │ more lines  │\n\
             │      x │             │\n\
             └────────┴─────────────┘\n"
        );
        let colored = render(&["Name", "Value"], &rows, Some(&columns), true);
        assert!(colored.contains("\x1b[1mNAME\x1b[0m"));
        assert!(colored.contains("     \x1b[31mx\x1b[0m │"));
    }
}
