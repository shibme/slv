//! The terminal of Windows

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io::{self, IsTerminal};
use std::iter;
use std::time::Duration;

use crossterm::tty::IsTty;
use crossterm_winapi::{Console, ConsoleMode, Handle, InputRecord, KeyEventRecord};

const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
const ENABLE_LINE_INPUT: u32 = 0x0002;
const ENABLE_ECHO_INPUT: u32 = 0x0004;
/// Arrow keys and pasted texts arrive like on other systems.
const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;
const VK_MENU: u16 = 0x12;

/// Git Bash can have a window without a console. What somebody types there arrives in whole lines, as if it came
/// from a file, so SLV would wait forever for a single key.
pub(crate) fn check_keys() -> io::Result<()> {
    fn is_only_a_pipe(stream: &(impl IsTerminal + IsTty)) -> bool {
        stream.is_terminal() && !stream.is_tty()
    }
    match is_only_a_pipe(&io::stdin())
        || is_only_a_pipe(&io::stdout())
        || is_only_a_pipe(&io::stderr())
    {
        true => Err(io::ErrorKind::Unsupported.into()),
        false => Ok(()),
    }
}

/// Forgets everything that was typed until now.
pub fn forget_keys() -> io::Result<()> {
    Console::from(Handle::current_in_handle()?).read_console_input()?;
    Ok(())
}

/// Whether somebody has typed more than what was read until now. Shift alone is a key as well for Windows:
/// `poll` takes it out of the queue and says that nothing is there, even if other keys follow.
pub fn has_more_keys() -> io::Result<bool> {
    let console = Console::from(Handle::current_in_handle()?);
    while console.number_of_console_input_events()? > 0 {
        if crossterm::event::poll(Duration::ZERO)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Ends SLV. Its exit code is what a shell on another system says after Ctrl+C.
pub(super) fn interrupt() -> io::Error {
    std::process::exit(130)
}

/// Whether the terminal knows more than plain text. Windows first wants to be asked for that.
pub(super) fn is_modern() -> bool {
    crossterm::ansi_support::supports_ansi()
}

pub(super) struct Terminal {
    input: Console,
    modes: ConsoleMode,
    before: u32,
    /// What was typed, but nobody wanted to know yet
    typed: RefCell<VecDeque<u8>>,
    /// Windows needs two keys for some characters, such as emojis.
    first_half: Cell<Option<u16>>,
}

impl Terminal {
    /// From now on, every key arrives at once and as it is, even Ctrl+C, and nothing of that is visible.
    pub(super) fn hide(forgets_keys: bool) -> io::Result<Self> {
        check_keys()?;
        let modes = ConsoleMode::from(Handle::current_in_handle()?);
        let before = modes.mode()?;
        let hidden = before & !(ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT);
        // Old versions of Windows don't know the last one.
        modes
            .set_mode(hidden | ENABLE_VIRTUAL_TERMINAL_INPUT)
            .or_else(|_| modes.set_mode(hidden))?;
        if forgets_keys {
            let _ = forget_keys();
        }
        Ok(Self {
            input: Console::from(Handle::current_in_handle()?),
            modes,
            before,
            typed: RefCell::default(),
            first_half: Cell::default(),
        })
    }

    pub(super) fn show_again(&self) {
        let _ = self.modes.set_mode(self.before);
    }

    pub(super) fn write(&self, text: &str) {
        let _ = Handle::current_out_handle()
            .and_then(|handle| Console::from(handle).write_char_buffer(text.as_bytes()));
    }

    /// What is typed, as long as somebody wants to know it. The rest is for the next question or program.
    pub(super) fn bytes(&self) -> impl Iterator<Item = io::Result<u8>> {
        iter::from_fn(|| {
            loop {
                if let Some(byte) = self.typed.borrow_mut().pop_front() {
                    return Some(Ok(byte));
                }
                if let Err(error) = self.read() {
                    return Some(Err(error));
                }
            }
        })
    }

    /// What was typed until now, without waiting for more.
    pub(super) fn typed(&self) -> Vec<u8> {
        self.waiting();
        self.typed.take().into()
    }

    /// How many bytes nobody has read yet.
    pub(super) fn waiting(&self) -> usize {
        let is_there = || self.input.number_of_console_input_events();
        while is_there().is_ok_and(|events| events > 0) && self.read().is_ok() {}
        self.typed.borrow().len()
    }

    /// Waits for the next key, or something else that Windows wants to tell.
    fn read(&self) -> io::Result<()> {
        if let InputRecord::KeyEvent(key) = self.input.read_single_input_event()? {
            let text = characters(&key, &self.first_half);
            self.typed.borrow_mut().extend(text.into_bytes());
        }
        Ok(())
    }
}

/// What a key stands for, which is nothing for Shift alone. Windows also tells when somebody lets go of a key.
/// But that only matters for Alt, after somebody has typed the number of a character with it.
fn characters(key: &KeyEventRecord, first_half: &Cell<Option<u16>>) -> String {
    let is_pressed = key.key_down || key.virtual_key_code == VK_MENU;
    if !is_pressed || key.u_char == 0 {
        return String::new();
    }
    if (0xd800..0xdc00).contains(&key.u_char) {
        first_half.set(Some(key.u_char));
        return String::new();
    }
    let units = first_half.take().into_iter().chain([key.u_char]);
    let text: String = char::decode_utf16(units).flatten().collect();
    // Whoever holds a key down may only arrive as one key.
    text.repeat(key.repeat_count.max(1).into())
}
