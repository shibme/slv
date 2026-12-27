//! YAML and JSON as text: where a value is in a file, and how it is written there. So a value can
//! be replaced without touching anything else, like comments, the order or the notation of numbers.

use granit_parser::{Event, Parser, ScalarStyle, ScanError, Span, options};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

/// Tags like `!!str` belong to YAML itself, all others to whoever reads the file.
const YAML_TAG_HANDLE: &str = "tag:yaml.org,2002:";

#[derive(Clone, Debug)]
pub(crate) enum Node<'a> {
    Scalar(Scalar<'a>),
    List(Vec<Node<'a>>),
    Map(Vec<(Node<'a>, Node<'a>)>),
    /// Another name for a value that is written elsewhere, which is given if it is a scalar.
    Alias(Option<Scalar<'a>>),
}

#[derive(Clone, Debug)]
pub(crate) struct Scalar<'a> {
    /// What it means, without quotes and escapes.
    pub text: Cow<'a, str>,
    pub style: ScalarStyle,
    /// The name of a tag of YAML itself, like `str`.
    pub tag: Option<String>,
    /// Its place in the source, with quotes. For a block, only the content is included.
    pub range: Range<usize>,
    /// Spaces in front of each line of a block.
    pub indent: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Json,
    Yaml,
    /// Anything that isn't made of names and values.
    Text,
}

type Events<'a> = Box<dyn Iterator<Item = Result<(Event<'a>, Span), ScanError>> + 'a>;

/// Reads all documents that a text consists of.
pub(crate) fn parse(source: &str) -> Result<Vec<Node<'_>>, String> {
    let options = options! {
        emit_comments: false,
        // YAML wants short names in front of a colon, but JSON has no such limit.
        simple_key_max_lookahead: 1 << 24,
    };
    let mut events: Events = Box::new(Parser::new_from_str_with_options(source, options));
    let mut documents = Vec::new();
    let mut anchors = HashMap::new();
    while let Some(next) = events.next() {
        let (event, span) = next.map_err(|error| error.to_string())?;
        if event.is_node() {
            documents.push(read_node(event, span, &mut events, &mut anchors)?);
        }
    }
    Ok(documents)
}

fn read_node<'a>(
    event: Event<'a>,
    span: Span,
    events: &mut Events<'a>,
    anchors: &mut HashMap<usize, Scalar<'a>>,
) -> Result<Node<'a>, String> {
    let mut children = |end: Event| {
        let mut nodes = Vec::new();
        loop {
            let (event, span) = events
                .next()
                .ok_or("unexpected end")?
                .map_err(|error| error.to_string())?;
            if event == end {
                return Ok::<_, String>(nodes);
            }
            nodes.push(read_node(event, span, events, anchors)?);
        }
    };
    Ok(match event {
        Event::SequenceStart(..) => Node::List(children(Event::SequenceEnd)?),
        Event::MappingStart(..) => {
            let mut nodes = children(Event::MappingEnd)?.into_iter();
            let mut entries = Vec::with_capacity(nodes.len() / 2);
            while let (Some(key), Some(value)) = (nodes.next(), nodes.next()) {
                entries.push((key, value));
            }
            Node::Map(entries)
        }
        Event::Scalar(text, style, anchor, tag) => {
            let range = span.byte_range().ok_or("unknown position")?;
            // Where nothing is written, the parser says `~`.
            let implicit = style == ScalarStyle::Plain && range.is_empty();
            let scalar = Scalar {
                text: if implicit { "".into() } else { text },
                style,
                tag: tag
                    .filter(|tag| tag.handle() == YAML_TAG_HANDLE)
                    .map(|tag| tag.suffix().to_string()),
                range,
                indent: span.indent.unwrap_or_default(),
            };
            if anchor != 0 {
                anchors.insert(anchor, scalar.clone());
            }
            Node::Scalar(scalar)
        }
        Event::Alias(anchor) => Node::Alias(anchors.get(&anchor).cloned()),
        other => return Err(format!("unexpected {other:?}")),
    })
}

impl Node<'_> {
    /// All keys and values, in the order of the source.
    pub fn scalars(&self) -> Vec<&Scalar<'_>> {
        match self {
            Node::Scalar(scalar) => vec![scalar],
            Node::List(items) => items.iter().flat_map(Node::scalars).collect(),
            Node::Map(entries) => entries
                .iter()
                .flat_map(|(key, value)| [key.scalars(), value.scalars()].concat())
                .collect(),
            Node::Alias(_) => Vec::new(),
        }
    }

    /// Calls `visit` with every value and the names that lead to it.
    pub fn visit_values<E>(
        &self,
        path: &mut Vec<String>,
        visit: &mut impl FnMut(&[String], &Scalar<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        let children: Vec<(String, &Node)> = match self {
            Node::Scalar(scalar) => return visit(path, scalar),
            Node::Alias(_) => return Ok(()),
            Node::List(items) => (0..).map(|n: usize| n.to_string()).zip(items).collect(),
            Node::Map(entries) => (0..)
                .zip(entries)
                .map(|(position, (key, value)): (usize, _)| match key {
                    Node::Scalar(key) | Node::Alias(Some(key)) => (key.text.to_string(), value),
                    _ => (position.to_string(), value),
                })
                .collect(),
        };
        for (name, child) in children {
            path.push(name);
            child.visit_values(path, visit)?;
            path.pop();
        }
        Ok(())
    }

    /// True if both have the same structure and the same texts, however they are written.
    fn means_the_same(&self, other: &Node<'_>) -> bool {
        match (self, other) {
            (Node::Scalar(a), Node::Scalar(b)) => a.text == b.text && a.is_text() == b.is_text(),
            (Node::List(a), Node::List(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.means_the_same(b))
            }
            (Node::Map(a), Node::Map(b)) => {
                let same = |(a, b): (&(Node, Node), &(Node, Node))| {
                    a.0.means_the_same(&b.0) && a.1.means_the_same(&b.1)
                };
                a.len() == b.len() && a.iter().zip(b).all(same)
            }
            (Node::Alias(_), Node::Alias(_)) => true,
            _ => false,
        }
    }

    fn scalars_mut(&mut self, change: &mut impl FnMut(&mut Scalar<'_>)) {
        match self {
            Node::Scalar(scalar) => change(scalar),
            Node::List(items) => items.iter_mut().for_each(|item| item.scalars_mut(change)),
            Node::Map(entries) => {
                for (key, value) in entries {
                    key.scalars_mut(change);
                    value.scalars_mut(change);
                }
            }
            Node::Alias(_) => {}
        }
    }
}

impl Scalar<'_> {
    pub fn is_null(&self) -> bool {
        match self.tag.as_deref() {
            Some(tag) => tag == "null",
            None => {
                self.style == ScalarStyle::Plain
                    && matches!(&*self.text, "" | "~" | "null" | "Null" | "NULL")
            }
        }
    }

    /// True for a text, false for something else like a number, a date or nothing at all.
    pub fn is_text(&self) -> bool {
        match self.tag.as_deref() {
            Some(tag) => matches!(tag, "str" | "binary"),
            None => self.style != ScalarStyle::Plain || is_plain_text(&self.text),
        }
    }
}

/// True if YAML takes something without quotes for a text. As in YAML 1.2, `yes` and `no` are.
fn is_plain_text(text: &str) -> bool {
    let is_word = matches!(
        text,
        "" | "~"
            | "null"
            | "Null"
            | "NULL"
            | "true"
            | "True"
            | "TRUE"
            | "false"
            | "False"
            | "FALSE"
            | "<<"
    );
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let is_special = matches!(unsigned, ".inf" | ".Inf" | ".INF")
        || matches!(text, ".nan" | ".NaN" | ".NAN")
        || is_number(&unsigned.replace('_', ""))
        || is_date(text);
    !is_word && !is_special
}

fn is_number(text: &str) -> bool {
    let digits_of =
        |text: &str, radix| !text.is_empty() && text.chars().all(|ch: char| ch.is_digit(radix));
    for (prefixes, radix) in [(["0x", "0X"], 16), (["0b", "0B"], 2), (["0o", "0O"], 8)] {
        if let Some(digits) = prefixes.iter().find_map(|prefix| text.strip_prefix(prefix)) {
            return digits_of(digits, radix);
        }
    }
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (text, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let exponent = exponent.map(|exponent| exponent.strip_prefix(['+', '-']).unwrap_or(exponent));
    digits_of(&format!("{whole}{fraction}"), 10)
        && exponent.is_none_or(|exponent| digits_of(exponent, 10))
}

/// `2001-12-31`, maybe with a time behind it.
fn is_date(text: &str) -> bool {
    let date_end = text.find(['T', 't', ' ']).unwrap_or(text.len());
    let (date, time) = text.split_at(date_end);
    let parts: Vec<&str> = date.split('-').collect();
    let is_part = |part: &str, len: std::ops::RangeInclusive<usize>| {
        len.contains(&part.len()) && part.bytes().all(|ch| ch.is_ascii_digit())
    };
    let is_time_char = |ch: char| ch.is_ascii_digit() || ":.+-Zz ".contains(ch);
    matches!(parts[..], [year, month, day]
        if is_part(year, 4..=4) && is_part(month, 1..=2) && is_part(day, 1..=2))
        && (time.is_empty() || time.contains(':') && time[1..].chars().all(is_time_char))
}

/// What a file is, by its content.
pub(crate) fn kind_of(content: &[u8]) -> Kind {
    let Ok(source) = std::str::from_utf8(content) else {
        return Kind::Text;
    };
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(source) {
        let has_names = value.is_object() || value.is_array();
        return if has_names { Kind::Json } else { Kind::Text };
    }
    match parse(source).as_deref() {
        Ok([Node::Map(_) | Node::List(_)]) => Kind::Yaml,
        _ => Kind::Text,
    }
}

/// What a file is, if it may be a template that nobody can read as YAML or JSON yet. Then only
/// its name tells, like `values.yaml.tmpl`. Otherwise many texts would pass for YAML.
pub(crate) fn kind_by_name(path: &Path, content: &str) -> Kind {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let has_extension = |extensions: &[&str]| {
        let mut parts = name.split('.').skip(1);
        parts.any(|part| extensions.iter().any(|ext| part.eq_ignore_ascii_case(ext)))
    };
    if has_extension(&["json"]) || serde_json::from_str::<serde_json::Value>(content).is_ok() {
        Kind::Json
    } else if has_extension(&["yaml", "yml"]) {
        Kind::Yaml
    } else {
        Kind::Text
    }
}

/// The names of all values that mean something else in another version of a file. That is an error
/// if the two can't be compared value by value.
pub(crate) fn changed_values(before: &str, after: &str) -> Result<Vec<String>, String> {
    let read = |source| {
        let mut values = Vec::new();
        for document in &parse(source)? {
            document.visit_values(&mut Vec::new(), &mut |path, value| {
                values.push((path.join("."), value.text.to_string(), value.is_text()));
                Ok::<_, String>(())
            })?;
        }
        Ok::<_, String>(values)
    };
    let (before, after) = (read(before)?, read(after)?);
    let same_names = before.iter().map(|value| &value.0);
    if !same_names.eq(after.iter().map(|value| &value.0)) {
        return Err("the file has other names in it".to_string());
    }
    let pairs = before.into_iter().zip(after);
    let changed = pairs.filter(|(before, after)| before != after);
    Ok(changed.map(|(before, _)| before.0).collect())
}

/// Puts new texts into ranges that don't overlap.
pub(crate) fn replace_ranges(source: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut result = String::with_capacity(source.len());
    let mut position = 0;
    for (range, text) in edits {
        result.push_str(&source[position..range.start]);
        result.push_str(&text);
        position = range.end;
    }
    result.push_str(&source[position..]);
    result
}

/// Exchanges values for other texts, each given with the place and the style of the old one.
pub(crate) fn replace_values(
    source: &str,
    kind: Kind,
    values: &[(Range<usize>, ScalarStyle, String)],
) -> Result<String, String> {
    let mut edits = Vec::new();
    for (range, style, text) in values {
        let quoted = match kind {
            Kind::Json => double_quoted(text),
            _ => format!("'{}'", text.replace('\'', "''")),
        };
        match style {
            ScalarStyle::Literal | ScalarStyle::Folded => {
                let (header, lines) =
                    block_parts(source, range).ok_or("a block without a start")?;
                edits.push((header, quoted));
                edits.push((lines, String::new()));
            }
            _ => edits.push((range.clone(), quoted)),
        }
    }
    let result = replace_ranges(source, edits);

    // Nobody should lose anything if this file is written in a way that wasn't thought of.
    let new_texts: HashMap<_, _> = values
        .iter()
        .map(|(range, _, text)| (range, text))
        .collect();
    let mut expected = parse(source)?;
    for document in &mut expected {
        document.scalars_mut(&mut |scalar| {
            if let Some(text) = new_texts.get(&scalar.range) {
                scalar.text = text.to_string().into();
                scalar.style = ScalarStyle::SingleQuoted;
            }
        });
    }
    let actual = parse(&result)?;
    let same = expected.len() == actual.len()
        && expected
            .iter()
            .zip(&actual)
            .all(|(a, b)| a.means_the_same(b));
    if !same {
        return Err("the values can't be replaced without damage to the file".to_string());
    }
    Ok(result)
}

/// The places of the `|` or `>` that starts a block, and of the lines that belong to it.
fn block_parts(source: &str, content: &Range<usize>) -> Option<(Range<usize>, Range<usize>)> {
    let before = &source[..content.start];
    let header_end = before.trim_end().len();
    let header_line = before[..header_end].rfind('\n').map_or(0, |at| at + 1);
    let line = &before[header_line..header_end];
    let header = line.match_indices(['|', '>']).find_map(|(at, _)| {
        let rest = &line[at + 1..];
        let flags = rest.len()
            - rest
                .trim_start_matches(|ch: char| matches!(ch, '+' | '-') || ch.is_ascii_digit())
                .len();
        let comment = &rest[flags..];
        let is_header = comment.trim().is_empty()
            || comment.starts_with([' ', '\t']) && comment.trim_start().starts_with('#');
        is_header.then_some(header_line + at..header_line + at + 1 + flags)
    })?;
    let lines_start = header_end + source[header_end..].find('\n')? + 1;
    // Empty lines at the end separate the block from what comes next.
    let last = content.start + source[content.clone()].trim_end().len();
    let lines_end = source[last..]
        .find('\n')
        .map_or(source.len(), |at| last + at + 1);
    Some((header, lines_start..lines_end))
}

/// Exchanges parts of a file. Between the quotes of a YAML or JSON file, a part may need to be
/// written in another way for the file to stay readable.
///
/// `parts` are the places in the order of the source, and what they become.
pub(crate) fn replace_parts(source: &str, kind: Kind, parts: &[(Range<usize>, String)]) -> String {
    let documents = match kind {
        Kind::Text => Vec::new(),
        Kind::Json | Kind::Yaml => parse(source).unwrap_or_default(),
    };
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut done = vec![false; parts.len()];
    for scalar in documents.iter().flat_map(Node::scalars) {
        let start = parts.partition_point(|(range, _)| range.start < scalar.range.start);
        let end = parts.partition_point(|(range, _)| range.end <= scalar.range.end);
        if start < end
            && let Some(text) = replace_in_scalar(source, kind, scalar, &parts[start..end])
        {
            edits.push((scalar.range.clone(), text));
            done[start..end].fill(true);
        }
    }
    let others = parts.iter().zip(done).filter(|(_, done)| !done);
    edits.extend(others.map(|(part, _)| part.clone()));
    replace_ranges(source, edits)
}

/// The source of a scalar in which some parts are replaced, or nothing if it doesn't matter how.
fn replace_in_scalar(
    source: &str,
    kind: Kind,
    scalar: &Scalar<'_>,
    parts: &[(Range<usize>, String)],
) -> Option<String> {
    let raw = &source[scalar.range.clone()];
    let replaced = |change: &dyn Fn(&str) -> String| {
        let edits = parts.iter().map(|(range, text)| {
            let start = range.start - scalar.range.start;
            (start..start + range.len(), change(text))
        });
        replace_ranges(raw, edits.collect())
    };
    let plain = replaced(&str::to_string);
    if matches!(scalar.style, ScalarStyle::Literal | ScalarStyle::Folded) {
        let indent = " ".repeat(scalar.indent);
        let is_outside = |line: &str| !line.trim().is_empty() && !line.starts_with(&indent);
        return Some(replaced(&|text| {
            if text.split('\n').skip(1).any(is_outside) {
                text.replace('\n', &format!("\n{indent}"))
            } else {
                text.to_string()
            }
        }));
    }

    // What the whole scalar should mean in the end.
    let mut meaning = String::new();
    let mut rest = &*scalar.text;
    for (range, text) in parts {
        let (before, after) = rest.split_once(&source[range.clone()])?;
        meaning.push_str(before);
        meaning.push_str(text);
        rest = after;
    }
    meaning.push_str(rest);
    let line_breaks = ['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'];
    let adds_lines = parts.iter().any(|(_, text)| text.contains(line_breaks));

    let reads_as = |text: &str| match parse(&format!("- {text}")).as_deref() {
        Ok([Node::List(items)]) => match &items[..] {
            [Node::Scalar(scalar)] => Some(scalar.text.to_string()),
            _ => None,
        },
        _ => None,
    };
    let is_fine = match (kind, scalar.style) {
        (Kind::Json, _) => serde_json::from_str::<String>(&plain).is_ok(),
        // A value may already be written for the inside of such quotes, for example with `\n`.
        (_, ScalarStyle::DoubleQuoted) => !adds_lines && reads_as(&plain).is_some(),
        _ => !adds_lines && reads_as(&plain).as_ref() == Some(&meaning),
    };
    if is_fine {
        return Some(plain);
    }
    let single_quoted = format!("'{}'", meaning.replace('\'', "''"));
    let can_be_single = scalar.style == ScalarStyle::SingleQuoted
        && !meaning.contains(is_special_char)
        && reads_as(&single_quoted).as_ref() == Some(&meaning);
    Some(if can_be_single {
        single_quoted
    } else {
        double_quoted(&meaning)
    })
}

/// Characters that a YAML file must not contain as they are, or that would end a line.
fn is_special_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}'
        )
}

/// A text in double quotes, which JSON and YAML read in the same way.
fn double_quoted(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for ch in text.chars() {
        match ch {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            ch if is_special_char(ch) => quoted.push_str(&format!("\\u{:04x}", u32::from(ch))),
            ch => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What yaml.v3 takes for a text.
    #[test]
    fn numbers_dates_and_words_are_no_texts() {
        for other in [
            "",
            "~",
            "null",
            "NULL",
            "true",
            "False",
            "1",
            "-1",
            "+5",
            "0",
            "007",
            "0x1F",
            "0b101",
            "0o17",
            "1_000",
            "1.30",
            ".5",
            "5.",
            "1e3",
            "1E-3",
            "-1.5e+10",
            ".inf",
            "-.Inf",
            "+.INF",
            ".NaN",
            "123456789012345678901234567890",
            "2024-01-01",
            "2024-1-2",
            "2024-01-01T10:20:30Z",
            "2024-01-01 10:20:30.5 +01:00",
        ] {
            assert!(!is_plain_text(other), "{other}");
        }
        for text in [
            "yes",
            "No",
            "on",
            "off",
            "y",
            "nUll",
            "tRue",
            "1.2.3",
            "12:30",
            "0x",
            "0xZZ",
            "0b12",
            "1e",
            "e3",
            ".",
            "-",
            "+",
            "--1",
            "1-2",
            "2024-01",
            "2024-01-01-01",
            "2024-01-01 is a day",
            "24-01-01",
            "abc",
            ".info",
            "1a",
        ] {
            assert!(is_plain_text(text), "{text}");
        }
    }

    #[test]
    fn a_file_is_known_by_its_content_or_its_name() {
        for (content, kind) in [
            (&b"{\"a\": 1}"[..], Kind::Json),
            (b" [1, 2]\n", Kind::Json),
            (b"a: 1\n", Kind::Yaml),
            (b"- a\n- b\n", Kind::Yaml),
            (b"\xef\xbb\xbfa: 1\n", Kind::Yaml),
            (b"\"text\"", Kind::Text),
            (b"123456\n", Kind::Text),
            (b"A=1\nB=2\n", Kind::Text),
            (b"a: 1\n---\nb: 2\n", Kind::Text),
            (b"a: [\n", Kind::Text),
            (b"", Kind::Text),
            (b"a: \xff\n", Kind::Text),
        ] {
            assert_eq!(kind_of(content), kind, "{content:?}");
        }
        let by_name = |name: &str, content| kind_by_name(Path::new(name), content);
        assert_eq!(by_name("x/a.json", "{{x}}"), Kind::Json);
        assert_eq!(by_name("x/a.json.tmpl", "{{x}}"), Kind::Json);
        assert_eq!(by_name("noname", "{\"a\": 1}"), Kind::Json);
        assert_eq!(by_name("values.YML.example", "a: {{x}}"), Kind::Yaml);
        assert_eq!(by_name("yaml", "a: b"), Kind::Text);
        assert_eq!(by_name("letter.txt", "Note: hello"), Kind::Text);
    }

    /// Replaces every text by its path, as `ref` does.
    fn replace_all(source: &str) -> String {
        let kind = kind_of(source.as_bytes());
        assert_ne!(kind, Kind::Text);
        let mut values = Vec::new();
        for document in &parse(source).unwrap() {
            let mut visit = |path: &[String], value: &Scalar| {
                if value.is_text() && !value.range.is_empty() {
                    let path = format!("<{}>", path.join("."));
                    values.push((value.range.clone(), value.style, path));
                }
                Ok::<_, String>(())
            };
            document.visit_values(&mut Vec::new(), &mut visit).unwrap();
        }
        replace_values(source, kind, &values).unwrap()
    }

    #[test]
    fn values_are_replaced_without_touching_anything_else() {
        for (source, expected) in [
            (
                "# About\nzeta: one   # first\nalpha: \"two\"\n\nnumber: 1.30\nhex: 0x1F\nmode: 0644\nnone:\nempty: ''\n",
                "# About\nzeta: '<zeta>'   # first\nalpha: '<alpha>'\n\nnumber: 1.30\nhex: 0x1F\nmode: 0644\nnone:\nempty: '<empty>'\n",
            ),
            (
                "a:\r\n  - x\r\n  - {b: y, c: [z, 1]}\r\n",
                "a:\r\n  - '<a.0>'\r\n  - {b: '<a.1.b>', c: ['<a.1.c.0>', 1]}\r\n",
            ),
            (
                "pem: |  # a | b\n  one\n\n  two\n\nnext: >-\n  folded\n  text\nlist:\n- |2-\n   x\n- y\n",
                "pem: '<pem>'  # a | b\n\nnext: '<next>'\nlist:\n- '<list.0>'\n- '<list.1>'\n",
            ),
            ("a: |\n  last", "a: '<a>'\n"),
            ("a|b: |\r\n  x\r\nc: d\r\n", "a|b: '<a|b>'\r\nc: '<c>'\r\n"),
            (
                "a: &x secret\nb: *x\nc: !!str 5\nd: !Ref name\ne: !!int \"5\"\n",
                "a: &x '<a>'\nb: *x\nc: !!str '<c>'\nd: !Ref '<d>'\ne: !!int \"5\"\n",
            ),
            (
                "a: one\n  two\nb: \"three\n  four\"\n? c\n: five\n",
                "a: '<a>'\nb: '<b>'\n? c\n: '<c>'\n",
            ),
            (
                "{\n\t\"a\" : \"x\\ud83d\\ude00\",\n\t\"b\":[1.30, 1E3, true, \"\"],\"c\":{}}",
                "{\n\t\"a\" : \"<a>\",\n\t\"b\":[1.30, 1E3, true, \"<b.3>\"],\"c\":{}}",
            ),
            ("\u{feff}\u{fc}: \u{e4}\n", "\u{feff}\u{fc}: '<\u{fc}>'\n"),
        ] {
            assert_eq!(replace_all(source), expected);
        }
        let long_key = "k".repeat(3000);
        let source = format!("{{\"{long_key}\": \"v\"}}");
        assert_eq!(
            replace_all(&source),
            source.replace("\"v\"", &format!("\"<{long_key}>\""))
        );
    }

    #[test]
    fn a_file_that_would_mean_something_else_is_refused() {
        // The place of the text is wrong on purpose.
        let values = [(4..5, ScalarStyle::Plain, "x".to_string())];
        assert!(replace_values("ab: cd\n", Kind::Yaml, &values).is_err());
    }

    #[test]
    fn parts_are_written_as_the_place_needs_it() {
        let replace = |kind, source: &str, value: &str| {
            let at = source.find("@@").unwrap();
            replace_parts(source, kind, &[(at..at + 2, value.to_string())])
        };
        for (source, value, expected) in [
            // As before, whenever that works.
            ("a: '@@'\n", "x", "a: 'x'\n"),
            ("a: \"@@\"\n", "x", "a: \"x\"\n"),
            ("a: 'https://@@/'\n", "x", "a: 'https://x/'\n"),
            ("a: b@@\n", " c", "a: b c\n"),
            // A value that was written for the inside of quotes.
            ("a: \"@@\"\n", "one\\ntwo", "a: \"one\\ntwo\"\n"),
            // Otherwise the file would be broken, or have another value.
            ("a: '@@'\n", "it's", "a: 'it''s'\n"),
            ("a: '@@'\n", "''", "a: ''''''\n"),
            ("a: '@@'\n", "C:\\new", "a: 'C:\\new'\n"),
            ("a: '@@'\n", "one\ntwo\n", "a: \"one\\ntwo\\n\"\n"),
            (
                "a: '-@@-' # c\n",
                "\t\u{1}\u{fc}",
                "a: \"-\\t\\u0001\u{fc}-\" # c\n",
            ),
            ("a: \"@@\"\n", "say \"hi\"", "a: \"say \\\"hi\\\"\"\n"),
            ("a: \"@@\"\n", "one\ntwo", "a: \"one\\ntwo\"\n"),
            ("a: \"x\\t@@\"\n", "\\d", "a: \"x\\t\\\\d\"\n"),
            ("a: b@@ # c\n", ": x", "a: \"b: x\" # c\n"),
            ("a: b@@\n", " # x", "a: \"b # x\"\n"),
            ("x@@: 1\n", "\n", "\"x\\n\": 1\n"),
            // Every line of a block has the same spaces in front.
            (
                "a: |\n    @@\nb: 1\n",
                "one\n\ntwo\n",
                "a: |\n    one\n    \n    two\n    \nb: 1\n",
            ),
            ("a: |\n  @@\n", "one\n  two\n", "a: |\n  one\n  two\n\n"),
            // This isn't a text in the file.
            ("a: {{@@}}\n", "x: 1", "a: {{x: 1}}\n"),
        ] {
            assert_eq!(
                replace(Kind::Yaml, source, value),
                expected,
                "{source}{value}"
            );
        }
        for (source, value, expected) in [
            ("{\"a\": \"@@\"}", "x", "{\"a\": \"x\"}"),
            ("{\"a\": \"@@\"}", "a\\nb", "{\"a\": \"a\\nb\"}"),
            ("{\"a\": \"@@\"}", "a\nb\t\"", "{\"a\": \"a\\nb\\t\\\"\"}"),
            ("{\"a\": \"-@@-\"}", "\\d", "{\"a\": \"-\\\\d-\"}"),
            ("{\"a\": @@}", "1.50", "{\"a\": 1.50}"),
        ] {
            assert_eq!(
                replace(Kind::Json, source, value),
                expected,
                "{source}{value}"
            );
        }
        // Nobody knows the rules of other files.
        assert_eq!(replace(Kind::Text, "A=\"@@\"\n", "\"\n"), "A=\"\"\n\"\n");
        // A file that can't be read yet.
        assert_eq!(
            replace(Kind::Yaml, "a: '@@'\n{{- end }}\n", "'"),
            "a: '''\n{{- end }}\n"
        );
    }
}
