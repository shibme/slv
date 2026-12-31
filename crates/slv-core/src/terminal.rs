//! Reads from the terminal key by key: an answer that takes only one, or lines that stay invisible.
//!
//! The terminal is hidden before the question is there, and stays that way until the last line. If it
//! went back to normal after every line, it would show what arrives in between. macOS would even mix
//! up a long text then: some parts of it would arrive twice, and others never.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::panic::resume_unwind;
use std::time::Duration;
use std::{iter, thread};

use rustix::io::ioctl_fionread;
use rustix::process::{Signal, getpid, kill_process};
use rustix::termios::{
    InputModes, LocalModes, OptionalActions, QueueSelector, SpecialCodeIndex, Termios, tcflush,
    tcgetattr, tcsetattr,
};

const CTRL_C: u8 = 0x03;
const CTRL_D: u8 = 0x04;
const CTRL_H: u8 = 0x08;
const CTRL_U: u8 = 0x15;
const CTRL_W: u8 = 0x17;
const ESCAPE: u8 = 0x1b;
const DELETE: u8 = 0x7f;

/// Forgets everything that was typed until now.
pub fn forget_keys() -> io::Result<()> {
    tcflush(File::open("/dev/tty")?, QueueSelector::IFlush)?;
    Ok(())
}

/// Asks with `prompt`, and returns what was typed or pasted then. Two empty lines end it, and so does
/// Ctrl+D. `is_rest_of_answer` says if a line only belongs to the question before.
#[expect(
    clippy::unbuffered_bytes,
    reason = "what somebody types after the text is for the next program"
)]
pub(crate) fn read_text(
    prompt: impl FnOnce(),
    is_rest_of_answer: impl Fn(&[u8]) -> bool,
) -> io::Result<Vec<u8>> {
    let mut terminal = HiddenTerminal::new(OptionalActions::Now)?;
    terminal.mark_pasted_text();
    prompt();
    let keys = Keys::new((&terminal.file).bytes(), || false);
    let lines = Cell::new(0);
    let text = put_together(keys, is_rest_of_answer, || {
        let _ = (&terminal.file).write_all(b"\n");
        lines.set(lines.get() + 1);
    });
    terminal.go_up(lines.get());
    drop(terminal);
    text?.ok_or_else(interrupt)
}

/// Asks with `question`, and waits for the key that answers it. `enter` is what Enter means.
#[expect(
    clippy::unbuffered_bytes,
    reason = "what somebody types after the answer is for the next question"
)]
pub(crate) fn read_answer(
    question: impl FnOnce(),
    enter: bool,
    is_rest_of_answer: impl Fn(&[u8]) -> bool,
) -> io::Result<bool> {
    // Nobody could know the question before it was there, so what was typed until now is no answer.
    let mut terminal = HiddenTerminal::new(OptionalActions::Flush)?;
    terminal.mark_pasted_text();
    question();
    let keys = Keys::new((&terminal.file).bytes(), || terminal.is_silent());
    let answer = find_answer(keys, enter, is_rest_of_answer);
    if matches!(answer, Ok(None)) {
        let _ = (&terminal.file).write_all(b"\n");
    }
    drop(terminal);
    answer?.ok_or_else(interrupt)
}

/// Asks for one line after the other. Nothing that somebody types is visible until this is dropped, also
/// while SLV is busy between two questions.
pub(crate) struct HiddenQuestions {
    terminal: HiddenTerminal,
    /// What was typed while SLV was busy
    early: VecDeque<u8>,
}

impl HiddenQuestions {
    pub(crate) fn begin() -> io::Result<Self> {
        Ok(Self {
            terminal: HiddenTerminal::new(OptionalActions::Now)?,
            early: VecDeque::new(),
        })
    }

    /// Asks with `prompt`, and returns the line that was typed then.
    #[expect(
        clippy::unbuffered_bytes,
        reason = "what somebody types after the line is for the next question"
    )]
    pub(crate) fn ask(
        &mut self,
        prompt: impl FnOnce(),
        is_rest_of_answer: impl Fn(&[u8]) -> bool,
    ) -> io::Result<Vec<u8>> {
        prompt();
        let mut later = (&self.terminal.file).bytes();
        let early = &mut self.early;
        let bytes = iter::from_fn(|| early.pop_front().map(Ok).or_else(|| later.next()));
        let line = one_line(Keys::new(bytes, || false), is_rest_of_answer);
        let _ = (&self.terminal.file).write_all(b"\n");
        line?.ok_or_else(|| self.interrupt())
    }

    /// Does something that takes a while. Nobody has to wait for it: what is typed in the meantime is for
    /// the next question, and Ctrl+C ends SLV at once.
    pub(crate) fn meanwhile<T: Send>(&mut self, work: impl FnOnce() -> T + Send) -> io::Result<T> {
        thread::scope(|scope| {
            let work = scope.spawn(work);
            loop {
                let is_finished = work.is_finished();
                self.early.extend(self.terminal.typed());
                if self.early.contains(&CTRL_C) {
                    return Err(self.interrupt());
                }
                if is_finished {
                    return Ok(work.join().unwrap_or_else(|panic| resume_unwind(panic)));
                }
                thread::sleep(Duration::from_millis(10));
            }
        })
    }

    fn interrupt(&self) -> io::Error {
        self.terminal.show_again();
        interrupt()
    }
}

/// Ends SLV like Ctrl+C does. So the terminal has to be back to normal before.
fn interrupt() -> io::Error {
    let _ = kill_process(getpid(), Signal::INT);
    io::Error::other("interrupted")
}

/// A terminal that shows nothing of what is typed, until this is dropped
struct HiddenTerminal {
    file: File,
    before: Termios,
    /// Knows more than plain text.
    is_modern: bool,
    marks_pasted_text: bool,
}

impl HiddenTerminal {
    fn new(when: OptionalActions) -> io::Result<Self> {
        let file = File::options().read(true).write(true).open("/dev/tty")?;
        let before = tcgetattr(&file)?;
        let mut modes = before.clone();
        // Every key arrives at once and as it is, even Ctrl+C.
        modes.local_modes -=
            LocalModes::ECHO | LocalModes::ECHONL | LocalModes::ICANON | LocalModes::ISIG;
        modes.input_modes -= InputModes::ICRNL;
        modes.special_codes[SpecialCodeIndex::VMIN] = 1;
        modes.special_codes[SpecialCodeIndex::VTIME] = 0;
        tcsetattr(&file, when, &modes)?;
        Ok(Self {
            file,
            before,
            is_modern: std::env::var_os("TERM").is_some_and(|term| term != "dumb"),
            marks_pasted_text: false,
        })
    }

    fn mark_pasted_text(&mut self) {
        if self.is_modern {
            let _ = self.file.write_all(b"\x1b[?2004h");
            self.marks_pasted_text = true;
        }
    }

    fn show_again(&self) {
        if self.marks_pasted_text {
            let _ = (&self.file).write_all(b"\x1b[?2004l");
        }
        let _ = tcsetattr(&self.file, OptionalActions::Now, &self.before);
    }

    /// Whatever comes next belongs right below the question, and not below the lines that Enter has
    /// made since then.
    fn go_up(&self, lines: usize) {
        if self.is_modern && lines > 0 {
            let _ = write!(&self.file, "\x1b[{lines}A\x1b[J");
        }
    }

    /// Whether nothing else arrives at once.
    fn is_silent(&self) -> bool {
        thread::sleep(Duration::from_millis(30));
        ioctl_fionread(&self.file).is_ok_and(|waiting| waiting == 0)
    }

    /// What was typed until now, without waiting for more.
    fn typed(&self) -> Vec<u8> {
        let mut bytes = vec![0; ioctl_fionread(&self.file).map_or(0, |waiting| waiting as usize)];
        let length = match bytes.is_empty() {
            true => 0,
            false => (&self.file).read(&mut bytes).unwrap_or(0),
        };
        bytes.truncate(length);
        bytes
    }
}

impl Drop for HiddenTerminal {
    fn drop(&mut self) {
        self.show_again();
    }
}

/// A key, and the number of the pasted text that it was in.
struct Key {
    byte: u8,
    paste: Option<usize>,
}

/// Leaves out what arrow keys and the like send, and what the terminal puts around a pasted text.
struct Keys<Bytes, IsSilent> {
    bytes: Bytes,
    /// All those begin with Esc. But if nothing follows, somebody has pressed Esc itself.
    is_silent: IsSilent,
    paste: Option<usize>,
    pastes: usize,
}

impl<Bytes, IsSilent> Keys<Bytes, IsSilent> {
    fn new(bytes: Bytes, is_silent: IsSilent) -> Self {
        Self {
            bytes,
            is_silent,
            paste: None,
            pastes: 0,
        }
    }
}

impl<Bytes, IsSilent> Iterator for Keys<Bytes, IsSilent>
where
    Bytes: Iterator<Item = io::Result<u8>>,
    IsSilent: Fn() -> bool,
{
    type Item = io::Result<Key>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut sequence: Option<Vec<u8>> = None;
        loop {
            let byte = match self.bytes.next()? {
                Ok(byte) => byte,
                Err(error) => return Some(Err(error)),
            };
            let key = Key {
                byte,
                paste: self.paste,
            };
            match &mut sequence {
                _ if byte == CTRL_C => return Some(Ok(key)),
                None if byte != ESCAPE || (self.is_silent)() => return Some(Ok(key)),
                None => sequence = Some(Vec::new()),
                Some(keys) => {
                    keys.push(byte);
                    let is_open = matches!(keys[0], b'[' | b'O')
                        && (keys.len() == 1 || !(0x40..=0x7e).contains(&byte));
                    if !is_open {
                        match keys.as_slice() {
                            b"[200~" => {
                                self.pastes += 1;
                                self.paste = Some(self.pastes);
                            }
                            b"[201~" => self.paste = None,
                            _ => {}
                        }
                        sequence = None;
                    }
                }
            }
        }
    }
}

/// Makes a text of all keys, until something ends it, or nothing if one of them is Ctrl+C.
fn put_together(
    keys: impl Iterator<Item = io::Result<Key>>,
    is_rest_of_answer: impl Fn(&[u8]) -> bool,
    after_enter: impl Fn(),
) -> io::Result<Option<Vec<u8>>> {
    let mut text = Vec::new();
    let mut line_start = 0;
    let mut after_return = None;
    let mut is_all_typed = true;
    for key in keys {
        let Key { byte, paste } = key?;
        let is_pasted = paste.is_some();
        is_all_typed &= !is_pasted;
        // A pasted text can have the line breaks of Windows.
        let is_second_half = std::mem::take(&mut after_return) == paste && byte == b'\n';
        match byte {
            CTRL_C => return Ok(None),
            b'\n' if is_pasted && is_second_half => {}
            b'\r' | b'\n' if is_all_typed && line_start == 0 && is_rest_of_answer(&text) => {
                text.clear();
            }
            b'\r' | b'\n' => {
                if byte == b'\r' {
                    after_return = paste;
                }
                text.push(b'\n');
                line_start = text.len();
                if !is_pasted {
                    after_enter();
                    if text == b"\n\n" || text.ends_with(b"\n\n\n") {
                        return Ok(Some(without_empty_lines(text)));
                    }
                }
            }
            b'\t' => text.push(byte),
            _ if is_pasted && byte.is_ascii_control() => {}
            CTRL_D if text.is_empty() => break,
            CTRL_D => return Ok(Some(without_empty_lines(text))),
            _ => change_line(&mut text, line_start, byte),
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

/// What a key does to the last line, which begins at `start`.
fn change_line(text: &mut Vec<u8>, start: usize, byte: u8) {
    match byte {
        CTRL_H | DELETE => {
            // A character can have several bytes. All but the first begin with the bits 10.
            while text.len() > start
                && text
                    .pop()
                    .is_some_and(|byte| byte & 0b1100_0000 == 0b1000_0000)
            {}
        }
        CTRL_U => text.truncate(start),
        CTRL_W => {
            let words = text[start..].trim_ascii_end();
            let last = words.iter().rposition(u8::is_ascii_whitespace);
            text.truncate(start + last.map_or(0, |space| space + 1));
        }
        _ if byte.is_ascii_control() => {}
        _ => text.push(byte),
    }
}

/// Makes a line of all keys until Enter, or nothing if one of them is Ctrl+C.
fn one_line(
    keys: impl Iterator<Item = io::Result<Key>>,
    is_rest_of_answer: impl Fn(&[u8]) -> bool,
) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    for key in keys {
        match key?.byte {
            CTRL_C => return Ok(None),
            CTRL_D if line.is_empty() => break,
            b'\r' | b'\n' if is_rest_of_answer(&line) => line.clear(),
            b'\r' | b'\n' => return Ok(Some(line)),
            byte => change_line(&mut line, 0, byte),
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

/// The empty lines at the end only say that this is all.
fn without_empty_lines(mut text: Vec<u8>) -> Vec<u8> {
    let end = text.iter().rposition(|&byte| byte != b'\n');
    text.truncate(end.map_or(0, |last| last + 1));
    text
}

/// True for yes, or nothing if one of the keys is Ctrl+C.
fn find_answer(
    keys: impl Iterator<Item = io::Result<Key>>,
    enter: bool,
    is_rest_of_answer: impl Fn(&[u8]) -> bool,
) -> io::Result<Option<bool>> {
    for key in keys {
        let Key { byte, paste } = key?;
        match byte {
            CTRL_C => return Ok(None),
            // Whoever pastes something here has not meant this question.
            _ if paste.is_some() => {}
            b'y' | b'Y' => return Ok(Some(true)),
            b'\r' | b'\n' if is_rest_of_answer(b"") => {}
            b'\r' | b'\n' => return Ok(Some(enter)),
            b'n' | b'N' | CTRL_D | ESCAPE => return Ok(Some(false)),
            _ => {}
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(keys: &str) -> impl Iterator<Item = io::Result<Key>> {
        Keys::new(keys.bytes().map(Ok), || false)
    }

    fn typed(text: &str) -> io::Result<Option<String>> {
        let text = put_together(keys(text), |_| false, || {})?;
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
    fn ctrl_d_ends_the_text_and_ctrl_c_drops_it() {
        for (keys, text) in [
            ("a value\x04b", "a value"),
            ("1\r2\x04", "1\n2"),
            ("1\r\r2\r\x04", "1\n\n2"),
            ("\x1b[200~1\r2\r\x1b[201~\x04", "1\n2"),
        ] {
            assert_eq!(typed(keys).unwrap().unwrap(), text, "{keys:?}");
        }
        for keys in [
            "\x03",
            "abc\r\x03",
            "abc\x1b\x03",
            "abc\x1b[\x03",
            "\x1b[200~abc\x03",
        ] {
            assert_eq!(typed(keys).unwrap(), None, "{keys:?}");
        }
        for keys in ["\x04", "abc", "abc\r"] {
            assert_eq!(
                typed(keys).unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof,
                "{keys:?}"
            );
        }
    }

    /// Many are used to `yes` and Enter, but SLV goes on after the first letter.
    #[test]
    fn the_rest_of_an_answer_is_no_part_of_the_text() {
        let rest = |line: &[u8]| matches!(line, b"" | b"es");
        for (typed, text) in [
            ("\rvalue\r\r\r", "value"),
            ("es\rvalue\r\r\r", "value"),
            ("es\res\r\r\r", "es"),
            ("essay\r\r\r", "essay"),
            ("value\r\r\r", "value"),
            ("\x1b[200~es\x1b[201~\r\r\r", "es"),
            ("\x1b[200~\rvalue\x1b[201~\r\r\r", "\nvalue"),
        ] {
            // Only the first line can belong to it.
            let is_first = Cell::new(true);
            let is_rest = |line: &[u8]| rest(line) && is_first.replace(false);
            let found = put_together(keys(typed), is_rest, || {}).unwrap().unwrap();
            assert_eq!(String::from_utf8(found).unwrap(), text, "{typed:?}");
        }
    }

    #[test]
    fn enter_ends_a_line() {
        let line = |typed: &str| {
            let line = one_line(keys(typed), |_| false)?;
            Ok::<_, io::Error>(line.map(|line| String::from_utf8(line).unwrap()))
        };
        for (typed, text) in [
            ("abc\r", "abc"),
            ("abc\nnext", "abc"),
            ("\r", ""),
            (" a b \r", " a b "),
            ("wrong\x15aüX\x7f\x7fb\r", "ab"),
            ("\x7f\x7fab\r", "ab"),
            ("one two\x17three\r", "one three"),
            (
                "a\x1b[Db\x1bOCc\x1b[1;5Dd\x1b[3~e\x1bxf\x01g\t\r",
                "abcdefg",
            ),
            // A terminal can also mark what was pasted if nobody has told it to.
            ("\x1b[200~abc\x1b[201~\r", "abc"),
            // Ctrl+D is only an answer if there is nothing else.
            ("abc\x04d\r", "abcd"),
        ] {
            assert_eq!(line(typed).unwrap().unwrap(), text, "{typed:?}");
        }
        for typed in ["\x03", "abc\x03", "abc\x1b[\x03"] {
            assert_eq!(line(typed).unwrap(), None, "{typed:?}");
        }
        for typed in ["\x04", "", "abc", "abc\x15\x04"] {
            let error = line(typed).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{typed:?}");
        }
        // Only the first line can still belong to another answer.
        let is_first = Cell::new(true);
        let is_rest = |line: &[u8]| matches!(line, b"" | b"es") && is_first.replace(false);
        let line = one_line(keys("es\res\r"), is_rest).unwrap().unwrap();
        assert_eq!(line, b"es");
    }

    #[test]
    fn a_single_key_is_an_answer() {
        let answer = |typed: &str| find_answer(keys(typed), false, |_| false).unwrap();
        for typed in [
            "y",
            "Y",
            "yes\r",
            "x?1y",
            "\x1b[A\x1bOBy",
            "\x1b[200~n\r\x1b[201~y",
        ] {
            assert_eq!(answer(typed), Some(true), "{typed:?}");
        }
        for typed in [
            "n",
            "N",
            "\r",
            "\n",
            "\x04",
            "qn",
            "\x1b[200~y\r\x1b[201~\r",
        ] {
            assert_eq!(answer(typed), Some(false), "{typed:?}");
        }
        assert_eq!(answer("x\x03y"), None);
        assert!(find_answer(keys("x"), false, |_| false).is_err());
        // Where Enter means yes, everything else stays the same.
        let answer = |typed: &str| find_answer(keys(typed), true, |_| false).unwrap();
        for (typed, expected) in [
            ("\r", Some(true)),
            ("x\n", Some(true)),
            ("n\r", Some(false)),
            ("\x04", Some(false)),
            ("\x03", None),
            ("\x1b[200~\r\x1b[201~n", Some(false)),
        ] {
            assert_eq!(answer(typed), expected, "{typed:?}");
        }

        // Esc alone means no, but it also begins what the arrow keys send.
        let answer = |typed: &str| {
            let keys = Keys::new(typed.bytes().map(Ok), || typed.len() == 1);
            find_answer(keys, false, |_| false).unwrap()
        };
        assert_eq!(
            (answer("\x1b"), answer("\x1b[Dy")),
            (Some(false), Some(true))
        );

        // The Enter after another answer is none for the next question.
        let is_late = Cell::new(false);
        let rest = |_: &[u8]| !is_late.replace(true);
        assert_eq!(find_answer(keys("\ry"), false, rest).unwrap(), Some(true));
        assert_eq!(find_answer(keys("\ry"), false, rest).unwrap(), Some(false));
    }
}
