//! Reads a text of several lines from the terminal, and keeps it invisible.
//!
//! The terminal stays hidden from the first line to the last. If it went back to normal after every
//! line, it would show what arrives in between. macOS would even mix up a long text then: some parts
//! of it would arrive twice, and others never.

use std::fs::File;
use std::io::{self, Read, Write};

use rustix::process::{Signal, getpid, kill_process};
use rustix::termios::{
    InputModes, LocalModes, OptionalActions, SpecialCodeIndex, Termios, tcgetattr, tcsetattr,
};

const CTRL_C: u8 = 0x03;
const CTRL_D: u8 = 0x04;
const CTRL_H: u8 = 0x08;
const CTRL_U: u8 = 0x15;
const CTRL_W: u8 = 0x17;
const ESCAPE: u8 = 0x1b;
const DELETE: u8 = 0x7f;

/// Asks with `prompt`, and returns what was typed or pasted then. Two empty lines end it.
#[expect(
    clippy::unbuffered_bytes,
    reason = "what somebody types after the text is for the next program"
)]
pub(crate) fn read(prompt: impl FnOnce()) -> io::Result<Vec<u8>> {
    let terminal = HiddenTerminal::new();
    // Without a terminal, this at least says what is missing.
    prompt();
    let terminal = terminal?;
    let text = put_together((&terminal.file).bytes(), || {
        let _ = (&terminal.file).write_all(b"\n");
    });
    drop(terminal);
    if let Some(text) = text? {
        return Ok(text);
    }
    // This ends SLV. So it has to wait until the terminal is back to normal.
    let _ = kill_process(getpid(), Signal::INT);
    Err(io::Error::other("interrupted"))
}

/// A terminal that shows nothing of what is typed, until this is dropped
struct HiddenTerminal {
    file: File,
    before: Termios,
    marks_pasted_text: bool,
}

impl HiddenTerminal {
    fn new() -> io::Result<Self> {
        let file = File::options().read(true).write(true).open("/dev/tty")?;
        let before = tcgetattr(&file)?;
        let mut modes = before.clone();
        // Every key arrives at once and as it is, even Ctrl+C.
        modes.local_modes -=
            LocalModes::ECHO | LocalModes::ECHONL | LocalModes::ICANON | LocalModes::ISIG;
        modes.input_modes -= InputModes::ICRNL;
        modes.special_codes[SpecialCodeIndex::VMIN] = 1;
        modes.special_codes[SpecialCodeIndex::VTIME] = 0;
        tcsetattr(&file, OptionalActions::Now, &modes)?;
        let mut terminal = Self {
            file,
            before,
            marks_pasted_text: std::env::var_os("TERM").is_some_and(|term| term != "dumb"),
        };
        terminal.mark_pasted_text(b"\x1b[?2004h");
        Ok(terminal)
    }

    fn mark_pasted_text(&mut self, switch: &[u8]) {
        if self.marks_pasted_text {
            let _ = self.file.write_all(switch);
        }
    }
}

impl Drop for HiddenTerminal {
    fn drop(&mut self) {
        self.mark_pasted_text(b"\x1b[?2004l");
        let _ = tcsetattr(&self.file, OptionalActions::Now, &self.before);
    }
}

/// Makes a text of all keys, until two empty lines end it, or nothing if one of them is Ctrl+C.
fn put_together(
    keys: impl Iterator<Item = io::Result<u8>>,
    after_enter: impl Fn(),
) -> io::Result<Option<Vec<u8>>> {
    let mut text = Vec::new();
    let mut line_start = 0;
    let mut sequence: Option<Vec<u8>> = None;
    let mut is_pasted = false;
    let mut after_return = false;
    for key in keys {
        let key = key?;
        let is_second_half = std::mem::take(&mut after_return) && key == b'\n';
        if key == CTRL_C {
            return Ok(None);
        }
        // Arrow keys and the like send several characters. So does the terminal, around a pasted text.
        if let Some(keys) = &mut sequence {
            keys.push(key);
            let is_open = matches!(keys[0], b'[' | b'O')
                && (keys.len() == 1 || !(0x40..=0x7e).contains(&key));
            if !is_open {
                match keys.as_slice() {
                    b"[200~" => is_pasted = true,
                    b"[201~" => is_pasted = false,
                    _ => {}
                }
                sequence = None;
            }
            continue;
        }
        match key {
            ESCAPE => sequence = Some(Vec::new()),
            // A pasted text can have the line breaks of Windows.
            b'\n' if is_pasted && is_second_half => {}
            b'\r' | b'\n' => {
                after_return = key == b'\r';
                text.push(b'\n');
                line_start = text.len();
                if !is_pasted {
                    after_enter();
                    if text == b"\n\n" || text.ends_with(b"\n\n\n") {
                        let end = text.iter().rposition(|&b| b != b'\n');
                        text.truncate(end.map_or(0, |last| last + 1));
                        return Ok(Some(text));
                    }
                }
            }
            b'\t' => text.push(key),
            _ if is_pasted && key.is_ascii_control() => {}
            CTRL_H | DELETE => {
                // A character can have several bytes. All but the first begin with the bits 10.
                while text.len() > line_start
                    && text
                        .pop()
                        .is_some_and(|byte| byte & 0b1100_0000 == 0b1000_0000)
                {}
            }
            CTRL_U => text.truncate(line_start),
            CTRL_W => {
                let words = text[line_start..].trim_ascii_end();
                let last = words.iter().rposition(u8::is_ascii_whitespace);
                text.truncate(line_start + last.map_or(0, |space| space + 1));
            }
            CTRL_D if text.len() == line_start => break,
            _ if key.is_ascii_control() => {}
            _ => text.push(key),
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(keys: &str) -> io::Result<Option<String>> {
        let text = put_together(keys.bytes().map(Ok), || {})?;
        Ok(text.map(|text| String::from_utf8(text).unwrap()))
    }

    #[test]
    fn two_empty_lines_end_the_text() {
        for (keys, text) in [
            ("a value\r\r\r", "a value"),
            ("a value\n\n\nand more", "a value"),
            ("1\r2\r\r4\r\r\r", "1\n2\n\n4"),
            ("\r1\r\r\r", "\n1"),
            ("\r\r", ""),
            (" 1 \r\t2\r\r\r", " 1 \n\t2"),
        ] {
            assert_eq!(typed(keys).unwrap().unwrap(), text, "{keys:?}");
        }
        assert_eq!(
            typed("a value\r\r").unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn mistakes_can_be_corrected() {
        for (keys, text) in [
            ("abcXY\x7f\x08d", "abcd"),
            ("aü\x7f🔑\x7f日\x7fb", "ab"),
            ("\x7f\x7fab", "ab"),
            ("wrong\x15right", "right"),
            ("one two\x17three", "one three"),
            ("one two  \x17three", "one three"),
            ("one\x17two", "two"),
            ("one\ttwo three\x17\x17four", "one\tfour"),
            ("a\x1b[Db\x1bOCc\x1b[1;5Dd\x1b[3~e\x1bxf\x01g", "abcdefg"),
            ("a\x04b", "ab"),
        ] {
            // None of them reaches the line before.
            let before = typed(&format!("before\r{keys}\r\r\r")).unwrap().unwrap();
            assert_eq!(before, format!("before\n{text}"), "{keys:?}");
        }
    }

    #[test]
    fn a_pasted_text_stays_as_it_is() {
        for (pasted, text) in [
            ("1\r\r\r\r2\t3", "1\n\n\n\n2\t3"),
            ("1\n\n\n2\n", "1\n\n\n2"),
            ("1\r\n\r\n\r\n2\r\n", "1\n\n\n2"),
            ("1\r2\n3\r\n\n4", "1\n2\n3\n\n4"),
            ("1\x7f\x15\x17\x042", "12"),
        ] {
            let keys = format!("a\x1b[200~{pasted}\x1b[201~\r\r\r");
            assert_eq!(
                typed(&keys).unwrap().unwrap(),
                format!("a{text}"),
                "{pasted:?}"
            );
        }
        // Before and after it, Enter is still Enter.
        let keys = "1\r\x1b[200~\n2\r\x1b[201~3\x7f4\r\r\r";
        assert_eq!(typed(keys).unwrap().unwrap(), "1\n\n2\n4");
    }

    #[test]
    fn ctrl_c_and_ctrl_d_leave_nothing() {
        for keys in [
            "\x03",
            "abc\r\x03",
            "abc\x1b\x03",
            "abc\x1b[\x03",
            "\x1b[200~abc\x03",
        ] {
            assert_eq!(typed(keys).unwrap(), None, "{keys:?}");
        }
        for keys in ["\x04", "abc\r\x04", "abc"] {
            assert_eq!(
                typed(keys).unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof,
                "{keys:?}"
            );
        }
    }
}
