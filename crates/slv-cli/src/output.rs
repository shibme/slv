//! What the user sees. The result goes to stdout, and everything that SLV says about it to stderr, so
//! that a file or another program only gets the result.
//!
//! Names and values may come from anybody, so none of them may control the terminal: move the cursor,
//! hide text or write into the clipboard.

use crate::failure::Failure;
use chrono::{DateTime, Local, TimeZone};
use clap::ValueEnum;
use serde::Serialize;
use slv_core::commons;
use slv_tui::support::terminal_width;
use std::io::{ErrorKind, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Prints a line of the result, which may have names from elsewhere in it.
macro_rules! say {
    ($($text:tt)*) => {
        $crate::output::write_out(($crate::output::printable(&format!($($text)*)) + "\n").as_bytes())
    };
}
pub(crate) use say;

/// Tells what the command has done.
macro_rules! done {
    ($($text:tt)*) => { $crate::output::print_done(&format!($($text)*)) };
}
pub(crate) use done;

/// Tells something else that a person should know.
macro_rules! note {
    ($($text:tt)*) => { $crate::output::print_note(&format!($($text)*)) };
}
pub(crate) use note;

/// What a shell reports for a program that has lost its reader.
const EXIT_BROKEN_PIPE: i32 = 141;

/// Whether the user only wants to hear about problems.
static IS_QUIET: AtomicBool = AtomicBool::new(false);

pub fn be_quiet() {
    IS_QUIET.store(true, Ordering::Relaxed);
}

/// Writes to stdout as it is. If the reader has gone, like `head` after its last line, SLV ends.
pub fn write_out(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::BrokenPipe => {
            std::process::exit(EXIT_BROKEN_PIPE);
        }
        Err(error) => {
            let failure = Failure::from(format!("the output can't be written: {error}"));
            print_failure(&failure);
            std::process::exit(failure.code);
        }
    }
}

pub fn print_done(text: &str) {
    if !IS_QUIET.load(Ordering::Relaxed) {
        let mark = match std::io::stderr().is_terminal() {
            true => in_color("✓ ", GREEN, colors_enabled(&std::io::stderr())),
            false => String::new(),
        };
        write_error(&format!("{mark}{}", one_line(text)));
    }
}

pub fn print_note(text: &str) {
    if !IS_QUIET.load(Ordering::Relaxed) {
        write_error(&one_line(text));
    }
}

pub fn print_warning(text: &str) {
    let label = in_color("warning:", YELLOW, colors_enabled(&std::io::stderr()));
    write_error(&format!("{label} {}", printable(text)));
}

pub fn print_failure(failure: &Failure) {
    if !failure.is_error {
        return print_note(&failure.text);
    }
    let label = in_color("error:", RED, colors_enabled(&std::io::stderr()));
    write_error(&format!("{label} {}", printable(&failure.text)));
    for line in failure.advice.lines() {
        write_error(&format!("  {}", printable(line)));
    }
}

/// Writes to stderr as it is, even if the user wants to hear little.
pub fn write_error(text: &str) {
    let _ = writeln!(std::io::stderr(), "{text}");
}

/// `1 secret` or `2 secrets`
pub fn count(number: usize, one: &str) -> String {
    match number {
        1 => format!("1 {one}"),
        _ => format!("{number} {one}s"),
    }
}

/// `a`, `a and b` or `a, b and c`. Nobody reads more than a few.
pub fn list(names: &[impl AsRef<str>]) -> String {
    const MOST: usize = 6;
    match names.len() > MOST {
        true => {
            let mut some: Vec<&str> = names[..MOST - 1].iter().map(AsRef::as_ref).collect();
            let others = format!("{} others", names.len() - some.len());
            some.push(&others);
            all(&some)
        }
        false => all(names),
    }
}

/// The same without an end. Whoever has to decide about something wants to see all of it.
pub fn all(names: &[impl AsRef<str>]) -> String {
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [others @ .., last] => format!("{} and {last}", others.join(", ")),
    }
}

/// A point in time, for people.
pub fn date<Zone: TimeZone>(time: &DateTime<Zone>) -> String {
    let time = time.with_timezone(&Local);
    time.format("%d %b %Y, %H:%M").to_string()
}

/// What scripts can read without knowing how a table looks today.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum DataFormat {
    Json,
    #[value(alias = "yml")]
    Yaml,
}

pub fn print_data(format: DataFormat, data: &impl Serialize) -> Result<(), Failure> {
    let text = match format {
        DataFormat::Json => commons::to_pretty_json(data)?,
        DataFormat::Yaml => {
            let value = serde_json::to_value(data).map_err(|error| error.to_string())?;
            commons::marshal_yaml_value(&value)?
        }
    };
    print_file(text.as_bytes());
    Ok(())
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

const BOLD: u8 = 1;
const RED: u8 = 31;
const GREEN: u8 = 32;
const YELLOW: u8 = 33;

/// The colors are bold, so that they are easy to see on every background.
fn in_color(text: &str, color: u8, is_wanted: bool) -> String {
    match (is_wanted, color) {
        (false, _) => text.to_string(),
        (true, BOLD) => format!("\x1b[1m{text}\x1b[0m"),
        (true, color) => format!("\x1b[1;{color}m{text}\x1b[0m"),
    }
}

pub fn colors_enabled(out: &impl IsTerminal) -> bool {
    let setting = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    use_colors(setting, out.is_terminal())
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

/// A title for a table or for what comes below it.
pub fn title(text: &str) -> String {
    in_color(&one_line(text), BOLD, colors_enabled(&std::io::stdout()))
}

pub struct Column {
    title: &'static str,
    kind: ColumnKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColumnKind {
    /// Always as wide as its longest text
    Name,
    /// If the window is narrow, its texts get more lines.
    Text,
    Number,
}

impl Column {
    pub const fn name(title: &'static str) -> Self {
        let kind = ColumnKind::Name;
        Self { title, kind }
    }

    pub const fn text(title: &'static str) -> Self {
        let kind = ColumnKind::Text;
        Self { title, kind }
    }

    pub const fn number(title: &'static str) -> Self {
        let kind = ColumnKind::Number;
        Self { title, kind }
    }
}

pub struct Cell {
    text: String,
    is_problem: bool,
}

impl Cell {
    pub fn problem(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_problem: true,
        }
    }
}

impl<Text: Into<String>> From<Text> for Cell {
    fn from(text: Text) -> Self {
        Self {
            text: text.into(),
            is_problem: false,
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

/// Prints a table that fits into the window, unless that is very small. A pipe has no width.
pub fn print_table(columns: &[Column], rows: &[Vec<Cell>]) {
    let out = std::io::stdout();
    let width = out.is_terminal().then(terminal_width).flatten();
    write_out(render(columns, rows, width, colors_enabled(&out)).as_bytes());
}

fn render(
    columns: &[Column],
    rows: &[Vec<Cell>],
    window: Option<usize>,
    has_colors: bool,
) -> String {
    const GAP: usize = 3;
    // A column without any text says nothing.
    let has_text = |&column: &usize| rows.iter().any(|row| !row[column].text.is_empty());
    let shown: Vec<usize> = (0..columns.len()).filter(has_text).collect();
    let texts_of = |column: usize| rows.iter().map(move |row| &row[column].text);
    let natural = |column: usize| {
        let lines = texts_of(column).flat_map(|text| text.split('\n'));
        let longest = lines.map(|line| one_line(line).width()).max().unwrap_or(0);
        longest.max(columns[column].title.width())
    };
    let mut widths: Vec<usize> = shown.iter().map(|&column| natural(column)).collect();
    if let Some(window) = window {
        let is_text = |place: &usize| columns[shown[*place]].kind == ColumnKind::Text;
        let (texts, others): (Vec<_>, Vec<_>) = (0..shown.len()).partition(is_text);
        let taken: usize = others.iter().map(|&place| widths[place] + GAP).sum();
        let gaps = GAP * texts.len().saturating_sub(1);
        let wanted: Vec<usize> = texts.iter().map(|&place| widths[place]).collect();
        let parts = share(window.saturating_sub(taken + gaps), &wanted);
        for (place, part) in texts.into_iter().zip(parts) {
            widths[place] = part;
        }
    }

    let mut out = String::new();
    let mut print_line = |texts: Vec<(&str, Option<u8>)>| {
        let mut line = String::new();
        let mut missing = 0;
        for (place, (text, color)) in texts.into_iter().enumerate() {
            let padding = widths[place].saturating_sub(text.width());
            let is_number = columns[shown[place]].kind == ColumnKind::Number;
            let (before, after) = if is_number {
                (padding, 0)
            } else {
                (0, padding)
            };
            missing += before;
            if !text.is_empty() {
                line.push_str(&" ".repeat(missing));
                line.push_str(&in_color(
                    text,
                    color.unwrap_or(BOLD),
                    has_colors && color.is_some(),
                ));
                missing = 0;
            } else {
                missing += text.width();
            }
            missing += after + GAP;
        }
        out.push_str(&line);
        out.push('\n');
    };
    let titles = shown
        .iter()
        .map(|&column| (columns[column].title, Some(BOLD)));
    print_line(titles.collect());
    for row in rows {
        let cells: Vec<Vec<String>> = (shown.iter().zip(&widths))
            .map(|(&column, &width)| {
                let lines = row[column].text.split('\n');
                lines
                    .flat_map(|line| wrap_line(&one_line(line), width))
                    .collect()
            })
            .collect();
        let height = cells.iter().map(Vec::len).max().unwrap_or(0);
        for number in 0..height {
            let line = shown.iter().zip(&cells).map(|(&column, lines)| {
                let text = lines.get(number).map_or("", String::as_str);
                (text, row[column].is_problem.then_some(RED))
            });
            print_line(line.collect());
        }
    }
    out
}

/// Divides a line between columns. Those that need less than their part leave the rest to the others.
fn share(mut width: usize, wanted: &[usize]) -> Vec<usize> {
    const NARROWEST: usize = 12;
    let mut order: Vec<usize> = (0..wanted.len()).collect();
    order.sort_by_key(|&column| wanted[column]);
    let mut widths = wanted.to_vec();
    for (place, column) in order.into_iter().enumerate() {
        let part = width / (wanted.len() - place);
        widths[column] = wanted[column].min(part.max(NARROWEST));
        width = width.saturating_sub(widths[column]);
    }
    widths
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

    fn table(window: Option<usize>, has_colors: bool) -> String {
        const COLUMNS: [Column; 5] = [
            Column::name("NAME"),
            Column::text("VALUE"),
            Column::text("HASH"),
            Column::number("READERS"),
            Column::text("PROBLEM"),
        ];
        let row = |name: &str, value: &str, readers: &str, problem: Cell| {
            vec![
                name.into(),
                value.into(),
                "".into(),
                readers.into(),
                problem,
            ]
        };
        let rows = [
            row("\u{79d8}\u{5bc6}", "one\ntwo\n\x1b[2J", "12", "".into()),
            row("abc", "a much longer text", "3", "".into()),
            row("x", "", "", Cell::problem("it is damaged")),
        ];
        render(&COLUMNS, &rows, window, has_colors)
    }

    #[test]
    fn a_table_only_has_what_it_needs() {
        // Nobody has a hash, so there is no column for it. And no line ends with spaces.
        assert_eq!(
            table(None, false),
            "NAME   VALUE                READERS   PROBLEM\n\
             \u{79d8}\u{5bc6}   one                       12\n       \
             two\n       \
             \\u{1b}[2J\n\
             abc    a much longer text         3\n\
             x                                     it is damaged\n"
        );
        assert_eq!(
            table(Some(46), false),
            "NAME   VALUE           READERS   PROBLEM\n\
             \u{79d8}\u{5bc6}   one                  12\n       \
             two\n       \
             \\u{1b}[2J\n\
             abc    a much longer         3\n       \
             text\n\
             x                                it is damaged\n"
        );
        let colored = table(None, true);
        assert!(colored.starts_with("\x1b[1mNAME\x1b[0m   \x1b[1mVALUE\x1b[0m"));
        assert!(colored.contains("   \x1b[1;31mit is damaged\x1b[0m\n"));
    }

    #[test]
    fn columns_share_what_fits_into_the_terminal() {
        assert_eq!(share(57, &[5, 28, 21]), [5, 28, 21]);
        assert_eq!(share(37, &[5, 28, 21]), [5, 16, 16]);
        assert_eq!(share(48, &[5, 18, 32]), [5, 18, 25]);
        // Below that, nobody could read it.
        assert_eq!(share(10, &[5, 28, 21]), [5, 12, 12]);
    }

    #[test]
    fn names_and_numbers_read_like_a_sentence() {
        assert_eq!(
            [0, 1, 2].map(|n| count(n, "value")),
            ["0 values", "1 value", "2 values"]
        );
        let names = ["a", "b", "c", "d", "e", "f", "g"];
        assert_eq!(list(&names[..1]), "a");
        assert_eq!(list(&names[..2]), "a and b");
        assert_eq!(list(&names[..6]), "a, b, c, d, e and f");
        assert_eq!(list(&names), "a, b, c, d, e and 2 others");
        assert_eq!(all(&names), "a, b, c, d, e, f and g");
    }
}
