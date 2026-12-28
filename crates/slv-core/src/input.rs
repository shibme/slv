//! Hidden/visible input, password policy, and confirmation prompts.

use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::sync::{Arc, Mutex};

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

impl PasswordPolicy {
    pub fn error(&self) -> String {
        format!(
            "password must be at least {} characters long, contain at least {} uppercase, {} lowercase, {} digits, and {} special characters",
            self.min_length,
            self.min_uppercase,
            self.min_lowercase,
            self.min_digits,
            self.min_special_chars
        )
    }

    pub fn validate(&self, password: &str) -> Result<(), String> {
        if password.len() < usize::from(self.min_length) {
            return Err(self.error());
        }
        let (mut upp, mut low, mut num, mut sym) = (0u8, 0u8, 0u8, 0u8);
        for ch in password.chars() {
            if ch.is_uppercase() {
                upp = upp.saturating_add(1);
            } else if ch.is_lowercase() {
                low = low.saturating_add(1);
            } else if ch.is_numeric() {
                num = num.saturating_add(1);
            } else if PWD_SPECIAL_CHARSET.contains(ch) {
                sym = sym.saturating_add(1);
            } else {
                return Err(self.error());
            }
        }
        if !(upp >= self.min_uppercase
            && low >= self.min_lowercase
            && num >= self.min_digits
            && sym >= self.min_special_chars)
        {
            return Err(self.error());
        }
        Ok(())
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

/// Asks for a text that stays invisible.
pub fn get_hidden_input(prompt: &str) -> Result<Vec<u8>, String> {
    if let Some(asker) = asker() {
        let answer = asker.hidden(prompt.trim_end().trim_end_matches(':'));
        return answer.ok_or_else(|| "nothing was entered".to_string());
    }
    print!("{prompt}");
    let _ = io::stdout().flush();
    let password = rpassword::read_password().map_err(|e| e.to_string())?;
    println!();
    Ok(password.into_bytes())
}

/// Asks for a text of several lines that stays invisible. Two empty lines end it.
pub fn get_multi_line_hidden_input(prompt: &str) -> Result<Vec<u8>, String> {
    read_hidden_lines(|| {
        if !prompt.is_empty() {
            println!("{prompt}");
        }
        println!("Press enter/return twice after finishing your input to submit.");
    })
    .map_err(|e| e.to_string())
}

#[cfg(unix)]
use crate::hidden_text::read as read_hidden_lines;

/// Windows shows nothing that arrives between two lines, so they can come one by one.
#[cfg(not(unix))]
fn read_hidden_lines(prompt: impl FnOnce()) -> io::Result<Vec<u8>> {
    prompt();
    let mut input = Vec::new();
    let mut empty_lines = 0usize;
    loop {
        let line = rpassword::read_password()?;
        let line_bytes = line.into_bytes();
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

/// Asks for a single word. Everything after it is left out.
pub fn get_visible_input(prompt: &str) -> Result<String, String> {
    if !prompt.is_empty() {
        print!("{prompt}");
        let _ = io::stdout().flush();
    }
    let mut line = String::new();
    let stdin = io::stdin();
    let mut lock = stdin.lock();
    let bytes = lock.read_line(&mut line).map_err(|e| e.to_string())?;
    if bytes == 0 {
        return Err("EOF".to_string());
    }
    let token = line.split_whitespace().next().unwrap_or("").to_string();
    if token.is_empty() {
        return Err("unexpected newline".to_string());
    }
    Ok(token)
}

/// Reads everything that is given to SLV.
pub fn read_buffer_from_stdin(prompt: &str) -> Vec<u8> {
    if !prompt.is_empty() {
        println!("{prompt}");
    }
    let mut input = Vec::new();
    let _ = io::stdin().read_to_end(&mut input);
    input
}

/// Asks a question. Only `allow_for` means yes, in upper or lower case.
pub fn get_confirmation(prompt: &str, allow_for: &str) -> Result<bool, String> {
    if let Some(asker) = asker() {
        return Ok(asker.confirm(prompt.trim_end().trim_end_matches("(y/n):").trim_end()));
    }
    let input = get_visible_input(prompt)?;
    Ok(input.eq_ignore_ascii_case(allow_for))
}

/// True if a person can answer.
pub fn is_interactive() -> bool {
    asker().is_some() || io::stdin().is_terminal()
}

/// Asks for a new password, and once more to be sure.
pub fn new_password_from_user(policy: Option<&PasswordPolicy>) -> Result<Vec<u8>, String> {
    let password = get_hidden_input("Enter a Password: ")?;
    let password_str = String::from_utf8_lossy(&password).into_owned();
    if let Some(policy) = policy {
        policy.validate(&password_str)?;
    }
    let confirm = get_hidden_input("Confirm Password: ")?;
    if password != confirm {
        return Err("passwords do not match".to_string());
    }
    Ok(password)
}
