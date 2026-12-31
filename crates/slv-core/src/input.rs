//! What SLV asks a person: texts that stay hidden, new passwords, and whether to go on.
//!
//! Questions go to stderr, so that they never end up in a file with the result.

use crate::commons;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the questions answer if nobody can see them.
pub const NO_TERMINAL: &str = "there is no terminal to ask in";
/// What they answer if somebody doesn't want to.
const NO_ANSWER: &str = "nothing was entered";

pub const PWD_SPECIAL_CHARSET: &str = "!@#$%^&*_-+=?:;,.|\\/[](){}<>";
pub const PWD_DEFAULT_MIN_LENGTH: u8 = 10;
pub const PWD_DEFAULT_MIN_UPPERCASE: u8 = 1;
pub const PWD_DEFAULT_MIN_LOWERCASE: u8 = 1;
pub const PWD_DEFAULT_MIN_DIGITS: u8 = 1;
pub const PWD_DEFAULT_MIN_SPECIAL_CHARS: u8 = 1;

#[derive(Debug, Clone, Copy)]
pub struct PasswordPolicy {
    pub min_length: u8,
    pub min_uppercase: u8,
    pub min_lowercase: u8,
    pub min_digits: u8,
    pub min_special_chars: u8,
}

impl Default for PasswordPolicy {
    fn default() -> Self {
        Self {
            min_length: PWD_DEFAULT_MIN_LENGTH,
            min_uppercase: PWD_DEFAULT_MIN_UPPERCASE,
            min_lowercase: PWD_DEFAULT_MIN_LOWERCASE,
            min_digits: PWD_DEFAULT_MIN_DIGITS,
            min_special_chars: PWD_DEFAULT_MIN_SPECIAL_CHARS,
        }
    }
}

/// How many characters of each kind there are, or have to be.
struct Characters {
    all: usize,
    uppercase: usize,
    lowercase: usize,
    digits: usize,
    special: usize,
}

impl PasswordPolicy {
    /// Everything that a password needs.
    pub fn rules(&self) -> String {
        self.missing(&Characters {
            all: 0,
            uppercase: 0,
            lowercase: 0,
            digits: 0,
            special: 0,
        })
        .unwrap_or_default()
    }

    /// Says what the password doesn't have yet.
    pub fn validate(&self, password: &str) -> Result<(), String> {
        let count =
            |is_wanted: fn(char) -> bool| password.chars().filter(|ch| is_wanted(*ch)).count();
        let is_special = |ch| PWD_SPECIAL_CHARSET.contains(ch);
        let is_possible =
            |ch: char| ch.is_uppercase() || ch.is_lowercase() || ch.is_numeric() || is_special(ch);
        if let Some(ch) = password.chars().find(|ch| !is_possible(*ch)) {
            let ch = match ch {
                ' ' => "a space".to_string(),
                _ => format!("{ch:?}"),
            };
            return Err(format!(
                "{ch} can't be in a password. Besides letters and digits, only these can: {PWD_SPECIAL_CHARSET}"
            ));
        }
        let missing = self.missing(&Characters {
            all: password.chars().count(),
            uppercase: count(char::is_uppercase),
            lowercase: count(char::is_lowercase),
            digits: count(char::is_numeric),
            special: count(is_special),
        });
        missing.map_or(Ok(()), |missing| {
            Err(format!("the password still needs {missing}"))
        })
    }

    fn missing(&self, found: &Characters) -> Option<String> {
        let needs = [
            (self.min_length, found.all, "", "characters"),
            (
                self.min_uppercase,
                found.uppercase,
                "an upper-case letter",
                "upper-case letters",
            ),
            (
                self.min_lowercase,
                found.lowercase,
                "a lower-case letter",
                "lower-case letters",
            ),
            (self.min_digits, found.digits, "a digit", "digits"),
            (
                self.min_special_chars,
                found.special,
                "a special character such as ! or #",
                "special characters such as ! or #",
            ),
        ];
        let missing = needs
            .into_iter()
            .filter(|(needed, has, ..)| usize::from(*needed) > *has);
        let missing = missing.map(|(needed, _, one, many)| match (needed, one) {
            (_, "") => format!("at least {needed} {many}"),
            (1, one) => one.to_string(),
            _ => format!("{needed} {many}"),
        });
        let missing: Vec<_> = missing.collect();
        (!missing.is_empty()).then(|| commons::enumerate(&missing))
    }
}

/// Asks the user in another way than with a line in the terminal, for programs that have a screen of
/// their own there.
pub trait Asker: Send + Sync {
    /// A text that stays invisible, or nothing if the user doesn't want to answer.
    fn hidden(&self, question: &str) -> Option<Vec<u8>>;
    fn confirm(&self, question: &str) -> bool;
}

static ASKER: Mutex<Option<Arc<dyn Asker>>> = Mutex::new(None);

/// From now on, every question goes there, whichever part of SLV has it.
pub fn set_asker(asker: Option<Arc<dyn Asker>>) {
    *ASKER.lock().expect("asker lock") = asker;
}

fn asker() -> Option<Arc<dyn Asker>> {
    ASKER.lock().expect("asker lock").clone()
}

/// When somebody has answered a question with a single key.
static ANSWERED: Mutex<Option<Instant>> = Mutex::new(None);

/// Many are used to `yes` and Enter. SLV goes on after the first letter, so what comes right after
/// that must not become a part of the next answer, or even of a secret.
fn is_rest_of_answer(line: &[u8]) -> bool {
    let mut answered = ANSWERED.lock().expect("answer lock");
    let is_rest = matches!(line, b"" | b"es")
        && answered.is_some_and(|time| time.elapsed() < Duration::from_secs(1));
    if is_rest {
        *answered = None;
    }
    is_rest
}

fn explain(error: &io::Error) -> String {
    let problem = match error.kind() {
        io::ErrorKind::UnexpectedEof => NO_ANSWER,
        _ => NO_TERMINAL,
    };
    problem.to_string()
}

fn show(text: &str) {
    let mut out = io::stderr();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

/// Asks for texts that stay invisible, one after the other.
pub(crate) enum HiddenInput {
    Asker(Arc<dyn Asker>),
    Terminal(HiddenQuestions),
}

impl HiddenInput {
    /// From now on, the terminal shows nothing of what somebody types, until this is dropped.
    pub(crate) fn begin() -> Result<Self, String> {
        match asker() {
            Some(asker) => Ok(Self::Asker(asker)),
            None => HiddenQuestions::begin()
                .map(Self::Terminal)
                .map_err(|error| explain(&error)),
        }
    }

    pub(crate) fn ask(&mut self, prompt: &str) -> Result<Vec<u8>, String> {
        match self {
            Self::Asker(asker) => asker
                .hidden(prompt.trim_end().trim_end_matches(':'))
                .ok_or_else(|| NO_ANSWER.to_string()),
            Self::Terminal(questions) => questions
                .ask(|| show(prompt), is_rest_of_answer)
                .map(|line| String::from_utf8_lossy(&line).into_owned().into_bytes())
                .map_err(|error| explain(&error)),
        }
    }

    /// Does something that takes a while before the next question.
    pub(crate) fn meanwhile<T: Send>(
        &mut self,
        work: impl FnOnce() -> T + Send,
    ) -> Result<T, String> {
        match self {
            Self::Asker(_) => Ok(work()),
            Self::Terminal(questions) => questions.meanwhile(work).map_err(|error| explain(&error)),
        }
    }
}

/// Asks for a text that stays invisible.
pub fn get_hidden_input(prompt: &str) -> Result<Vec<u8>, String> {
    HiddenInput::begin()?.ask(prompt)
}

/// Asks for a text of several lines that stays invisible. Two empty lines end it.
pub fn get_multi_line_hidden_input(what: &str) -> Result<Vec<u8>, String> {
    const END: &str = match cfg!(unix) {
        true => "Press Enter three times to finish, or Ctrl+D:",
        false => "Press Enter three times to finish:",
    };
    let prompt = || show(&format!("{what} (stays hidden). {END}\n"));
    read_hidden_lines(prompt, is_rest_of_answer).map_err(|error| explain(&error))
}

#[cfg(unix)]
pub(crate) use crate::terminal::HiddenQuestions;
#[cfg(unix)]
pub use crate::terminal::forget_keys;
#[cfg(unix)]
use crate::terminal::{read_answer, read_text as read_hidden_lines};
#[cfg(not(unix))]
use crossterm_winapi::{Console, Handle};

/// Windows shows nothing that arrives between two questions, and Ctrl+C always ends SLV there.
#[cfg(not(unix))]
pub(crate) struct HiddenQuestions;

#[cfg(not(unix))]
impl HiddenQuestions {
    fn begin() -> io::Result<Self> {
        Ok(Self)
    }

    fn ask(
        &mut self,
        prompt: impl Fn(),
        is_rest_of_answer: impl Fn(&[u8]) -> bool,
    ) -> io::Result<Vec<u8>> {
        loop {
            prompt();
            // This also ends the line of the question, but not after Ctrl+D.
            let line = rpassword::read_password().inspect_err(|_| show("\n"))?;
            if !is_rest_of_answer(line.as_bytes()) {
                return Ok(line.into_bytes());
            }
        }
    }

    fn meanwhile<T>(&mut self, work: impl FnOnce() -> T) -> io::Result<T> {
        Ok(work())
    }
}

/// Windows also shows nothing that arrives between two lines, so they can come one by one.
#[cfg(not(unix))]
fn read_hidden_lines(
    prompt: impl FnOnce(),
    is_rest_of_answer: impl Fn(&[u8]) -> bool,
) -> io::Result<Vec<u8>> {
    prompt();
    let mut input = Vec::new();
    let mut empty_lines = 0usize;
    loop {
        let line = rpassword::read_password()?;
        let line_bytes = line.into_bytes();
        if input.is_empty() && empty_lines == 0 && is_rest_of_answer(&line_bytes) {
            continue;
        }
        if line_bytes.is_empty() {
            empty_lines += 1;
            if empty_lines == 2 {
                break;
            }
        } else {
            input.extend(std::iter::repeat_n(b'\n', empty_lines));
            if !input.is_empty() {
                input.push(b'\n');
            }
            input.extend_from_slice(&line_bytes);
            empty_lines = 0;
        }
    }
    Ok(input)
}

/// Forgets everything that was typed until now.
#[cfg(not(unix))]
pub fn forget_keys() -> io::Result<()> {
    Console::from(Handle::current_in_handle()?).read_console_input()?;
    Ok(())
}

/// Whether somebody has typed more than what was read until now. Shift alone is a key as well for Windows:
/// `poll` takes it out of the queue and says that nothing is there, even if other keys follow.
#[cfg(not(unix))]
pub fn has_more_keys() -> io::Result<bool> {
    let console = Console::from(Handle::current_in_handle()?);
    while console.number_of_console_input_events()? > 0 {
        if crossterm::event::poll(Duration::ZERO)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Asks with `question`, and waits for the key that answers it. `enter` is what Enter means.
#[cfg(not(unix))]
fn read_answer(
    question: impl FnOnce(),
    enter: bool,
    is_rest_of_answer: impl Fn(&[u8]) -> bool,
) -> io::Result<bool> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};

    let answer = || loop {
        let Event::Key(key) = event::read()? else {
            continue;
        };
        // Windows also tells when somebody lets go of a key.
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Char('c' | 'C') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Ok(None);
            }
            KeyCode::Char('y' | 'Y') => return Ok(Some(true)),
            KeyCode::Enter if is_rest_of_answer(b"") => {}
            KeyCode::Enter => return Ok(Some(enter)),
            KeyCode::Char('n' | 'N') | KeyCode::Esc => return Ok(Some(false)),
            _ => {}
        }
    };
    enable_raw_mode()?;
    // Nobody could know the question before it was there, so what was typed until now is no answer.
    let _ = forget_keys();
    question();
    let answer: io::Result<Option<bool>> = answer();
    let _ = disable_raw_mode();
    answer?.ok_or_else(|| {
        show("\n");
        std::process::exit(130)
    })
}

/// Reads everything that is given to SLV. If that is a person, `what` tells them what to type.
pub fn read_buffer_from_stdin(what: &str) -> Vec<u8> {
    const END: &str = match cfg!(windows) {
        true => "Ctrl+Z and Enter end it",
        false => "Ctrl+D ends it",
    };
    let mut stdin = io::stdin();
    if stdin.is_terminal() {
        show(&format!("{what}. {END}:\n"));
    }
    let mut input = Vec::new();
    let _ = stdin.read_to_end(&mut input);
    input
}

/// Asks a question. In a terminal, a single key is enough, and Enter means no. A script can give the
/// answer as a line.
pub fn confirm(question: &str) -> Result<bool, String> {
    if let Some(asker) = asker() {
        return Ok(asker.confirm(question));
    }
    if io::stdin().is_terminal()
        && let Ok(answer) = ask_for_key(&format!("{question} [y/N] "), false)
    {
        return Ok(answer);
    }
    let answer = read_line()?;
    Ok(["y", "yes"]
        .iter()
        .any(|yes| answer.eq_ignore_ascii_case(yes)))
}

/// Offers something that most people want in this moment, so Enter means yes. There is no answer if
/// nobody sees the question.
pub fn offer(question: &str) -> Option<bool> {
    let is_visible = io::stdin().is_terminal() && io::stderr().is_terminal();
    let ask = || ask_for_key(&format!("{question} [Y/n] "), true).ok();
    is_visible.then(ask).flatten()
}

/// A single key is enough, and `enter` is what Enter means.
fn ask_for_key(question: &str, enter: bool) -> io::Result<bool> {
    let answer = read_answer(|| show(question), enter, is_rest_of_answer)?;
    show(if answer { "y\n" } else { "n\n" });
    *ANSWERED.lock().expect("answer lock") = Some(Instant::now());
    Ok(answer)
}

/// Asks before something that nobody can undo, so a single key is not enough.
pub fn confirm_with_yes(question: &str) -> Result<bool, String> {
    if let Some(asker) = asker() {
        return Ok(asker.confirm(question));
    }
    let is_terminal = io::stdin().is_terminal();
    if is_terminal {
        show(&format!("{question} Type yes to go on: "));
    }
    let answer = read_line();
    if is_terminal && answer.is_err() {
        // Ctrl+D doesn't end the line.
        show("\n");
    }
    Ok(answer?.eq_ignore_ascii_case("yes"))
}

fn read_line() -> Result<String, String> {
    let mut line = String::new();
    let read = io::stdin().lock().read_line(&mut line);
    match read.map_err(|error| error.to_string())? {
        0 => Err(NO_ANSWER.to_string()),
        _ => Ok(line.trim().to_string()),
    }
}

/// True if a person can answer.
pub fn is_interactive() -> bool {
    asker().is_some() || io::stdin().is_terminal()
}

/// True if the user can simply try again, because SLV asks in the terminal itself.
pub(crate) fn asks_in_terminal() -> bool {
    asker().is_none() && io::stdin().is_terminal()
}

/// Asks for a new password, and once more to be sure, until it is as it has to be.
pub fn new_password_from_user(policy: Option<&PasswordPolicy>) -> Result<Vec<u8>, String> {
    if !is_interactive() {
        return Err("only a person in a terminal can choose a password".to_string());
    }
    if let Some(policy) = policy {
        show(&format!("Your password needs {}.\n", policy.rules()));
    }
    // Many type it twice without waiting for the second question.
    let mut input = HiddenInput::begin()?;
    loop {
        let password = input.ask("New password: ")?;
        if let Some(policy) = policy
            && let Err(problem) = policy.validate(&String::from_utf8_lossy(&password))
        {
            show(&format!("Try again: {problem}.\n"));
            continue;
        }
        if password == input.ask("The same again: ")? {
            return Ok(password);
        }
        show("Try again: the two were not the same.\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_that_is_not_good_enough_is_told_why() {
        let policy = PasswordPolicy::default();
        assert_eq!(
            policy.rules(),
            "at least 10 characters, an upper-case letter, a lower-case letter, a digit and a special character such as ! or #"
        );
        for password in ["Correct-Horse-1", "ÄÖÜ-äöü-123", "<Aa1>{}[]()"] {
            assert_eq!(policy.validate(password), Ok(()), "{password}");
        }
        for (password, problem) in [
            ("", policy.rules()),
            ("Aa1!", "at least 10 characters".to_string()),
            ("ää-ÄÄ-11", "at least 10 characters".to_string()),
            ("correct-horse-1", "an upper-case letter".to_string()),
            ("Correct Horse", String::new()),
            (
                "correcthorse",
                "an upper-case letter, a digit and a special character such as ! or #".to_string(),
            ),
        ] {
            let error = policy.validate(password).unwrap_err();
            match problem.is_empty() {
                true => assert!(
                    error.starts_with("a space can't be in a password"),
                    "{error}"
                ),
                false => assert_eq!(error, format!("the password still needs {problem}")),
            }
        }
        let policy = PasswordPolicy {
            min_length: 0,
            min_digits: 3,
            ..policy
        };
        assert_eq!(
            policy.validate("Aa!1").unwrap_err(),
            "the password still needs 3 digits"
        );
    }
}
