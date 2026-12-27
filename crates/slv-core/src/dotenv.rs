//! Files with lines like `NAME=value`, as many tools read them.

use std::collections::BTreeMap;

struct Reader<'a> {
    text: &'a str,
    position: usize,
}

/// Reads all values. A name that comes twice has its last value.
///
/// Values may be in quotes, and then go over several lines. In double quotes, `\n`, `\r`, `\t`,
/// `\"`, `\\` and `\$` stand for one character. Outside of single quotes, `$NAME` and `${NAME}`
/// become the value of a name further up in the file, but stay as they are for any other name.
pub(crate) fn parse(text: &str) -> Result<BTreeMap<String, String>, String> {
    // In a file from Windows, the line breaks inside of values are from Windows as well.
    let is_from_windows = text.matches('\n').count() == text.matches("\r\n").count();
    let text = if is_from_windows {
        text.replace("\r\n", "\n")
    } else {
        text.to_string()
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut reader = Reader { text, position: 0 };
    let mut values = BTreeMap::new();
    while reader.position < text.len() {
        let line = text[..reader.position].matches('\n').count() + 1;
        let entry = reader.read_entry(&values);
        if let Some((name, value)) = entry.map_err(|error| format!("line {line}: {error}"))? {
            values.insert(name, value);
        }
    }
    Ok(values)
}

impl<'a> Reader<'a> {
    /// What is left of the current line. Goes to the next one.
    fn take_line(&mut self) -> &'a str {
        let rest = &self.text[self.position..];
        let (line, skipped) = match rest.split_once('\n') {
            Some((line, _)) => (line, line.len() + 1),
            None => (rest, rest.len()),
        };
        self.position += skipped;
        line
    }

    fn read_entry(
        &mut self,
        known: &BTreeMap<String, String>,
    ) -> Result<Option<(String, String)>, String> {
        let start = self.position;
        let line = self.take_line();
        let entry = line.trim();
        if entry.is_empty() || entry.starts_with('#') {
            return Ok(None);
        }
        // A colon between name and value is possible too.
        let separator = line.find(['=', ':']).ok_or("there is no `=`")?;
        let name = line[..separator].trim();
        let name = match name.strip_prefix("export") {
            Some(rest) if rest.starts_with(char::is_whitespace) => rest.trim_start(),
            _ => name,
        };
        if name.is_empty() {
            return Err("there is no name in front of the `=`".to_string());
        }
        let value = line[separator + 1..].trim_start();
        let value = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                self.position = start + line.len() - value.len() + 1;
                let value = self.read_quoted(quote, known)?;
                let rest = self.take_line().trim();
                if !rest.is_empty() && !rest.starts_with('#') {
                    return Err(format!("there is something behind the closing {quote}"));
                }
                value
            }
            _ => expand(without_comment(value), known, false),
        };
        Ok(Some((name.to_string(), value)))
    }

    /// Reads up to the closing quote, which may be in another line.
    fn read_quoted(
        &mut self,
        quote: char,
        known: &BTreeMap<String, String>,
    ) -> Result<String, String> {
        let rest = &self.text[self.position..];
        let mut is_escaped = false;
        let end = rest.find(|ch| {
            let is_end = ch == quote && !is_escaped;
            is_escaped = ch == '\\' && !is_escaped && quote == '"';
            is_end
        });
        let end = end.ok_or_else(|| format!("the closing {quote} is missing"))?;
        self.position += end + 1;
        Ok(match quote {
            '"' => expand(&rest[..end], known, true),
            _ => rest[..end].to_string(),
        })
    }
}

fn without_comment(value: &str) -> &str {
    let mut previous = ' ';
    let end = value.find(|ch: char| {
        let is_comment = ch == '#' && previous.is_whitespace();
        previous = ch;
        is_comment
    });
    value[..end.unwrap_or(value.len())].trim_end()
}

fn expand(value: &str, known: &BTreeMap<String, String>, has_escapes: bool) -> String {
    let mut result = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find(['\\', '$']) {
        result.push_str(&rest[..at]);
        rest = &rest[at..];
        let (text, len) = match rest.chars().nth(1) {
            Some('$') if rest.starts_with('\\') => ("$", 2),
            Some(ch) if rest.starts_with('\\') && has_escapes => match ch {
                'n' => ("\n", 2),
                'r' => ("\r", 2),
                't' => ("\t", 2),
                '"' => ("\"", 2),
                '\\' => ("\\", 2),
                _ => ("\\", 1),
            },
            _ => match variable(rest) {
                Some((name, len)) if known.contains_key(name) => (known[name].as_str(), len),
                _ => (&rest[..1], 1),
            },
        };
        result.push_str(text);
        rest = &rest[len..];
    }
    result + rest
}

/// The name and the length of a `$NAME` or `${NAME}` at the start of a text.
fn variable(text: &str) -> Option<(&str, usize)> {
    let is_part = |ch: char| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_';
    let text = text.strip_prefix('$')?;
    let (name, len) = match text.strip_prefix('{') {
        Some(rest) => {
            let name = rest.split_once('}')?.0;
            (name, name.len() + 3)
        }
        None => {
            let name = &text[..text.find(|ch| !is_part(ch)).unwrap_or(text.len())];
            (name, name.len() + 1)
        }
    };
    (!name.is_empty() && name.chars().all(is_part)).then_some((name, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value_of(line: &str) -> String {
        let text = format!("USER_1=joe\n{line}\n");
        parse(&text).unwrap().remove("X").unwrap()
    }

    #[test]
    fn values_are_read_as_other_tools_do() {
        for (line, expected) in [
            ("X=abc", "abc"),
            ("X = spaced value  ", "spaced value"),
            ("export X=1", "1"),
            ("export\tX=1", "1"),
            ("  X=1", "1"),
            ("X: with colon", "with colon"),
            ("X=a=b==", "a=b=="),
            ("X=", ""),
            ("X= # comment", ""),
            ("X=value # one # two", "value"),
            ("X=a#b", "a#b"),
            ("X=#b", ""),
            ("X=\"a # b\" # comment", "a # b"),
            ("X='it is $USER_1 \\n raw'", "it is $USER_1 \\n raw"),
            ("X='C:\\'", "C:\\"),
            (
                r#"X="line1\nline2\ttab \"q\" back\\slash""#,
                "line1\nline2\ttab \"q\" back\\slash",
            ),
            (r#"X="C:\\new""#, "C:\\new"),
            (r#"X="ends with \\""#, "ends with \\"),
            (r#"X="\d+""#, "\\d+"),
            (r"X=C:\new", "C:\\new"),
            (
                "X=\"-----BEGIN-----\nabc\n-----END-----\"",
                "-----BEGIN-----\nabc\n-----END-----",
            ),
            ("X='a\n\n# b'", "a\n\n# b"),
            ("X=\u{fc}ber", "\u{fc}ber"),
            ("X=$USER_1/${USER_1}@", "joe/joe@"),
            ("X=\"$USER_1\"", "joe"),
            (r"X=\$USER_1", "$USER_1"),
            (r#"X="\$USER_1""#, "$USER_1"),
            (
                "X=$UNKNOWN/${NOPE}/$user/${}/$",
                "$UNKNOWN/${NOPE}/$user/${}/$",
            ),
            ("X=pa$$word$", "pa$$word$"),
            ("X=$USER_12", "$USER_12"),
            ("X=${USER_1", "${USER_1"),
        ] {
            assert_eq!(value_of(line), expected, "{line}");
        }
    }

    #[test]
    fn mistakes_are_reported_with_their_line() {
        for (text, expected) in [
            ("A=1\n\nB\n", "line 3: there is no `=`"),
            ("A=1\n=x", "line 2: there is no name in front of the `=`"),
            ("A=\"x\nB=1\n", "line 1: the closing \" is missing"),
            (
                "A='x\\'s'",
                "line 1: there is something behind the closing '",
            ),
            (
                "A=\"m\nn\"\nB=\"x\"y\n",
                "line 3: there is something behind the closing \"",
            ),
        ] {
            assert_eq!(parse(text).unwrap_err(), expected);
        }
    }

    #[test]
    fn line_breaks_and_repeated_names() {
        let values = parse("\u{feff}A=1\r\nB=\"x\r\ny\"\r\nA=2").unwrap();
        assert_eq!((&*values["A"], &*values["B"]), ("2", "x\ny"));
        let values = parse("A=\"x\r\ny\"\nB=2\n").unwrap();
        assert_eq!(values["A"], "x\r\ny");
        assert!(parse("").unwrap().is_empty());
        assert!(parse("\n# only a comment").unwrap().is_empty());
    }
}
