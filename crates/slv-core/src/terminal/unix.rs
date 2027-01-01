//! The terminal of macOS and Linux

use std::fs::File;
use std::io::{self, Read, Write};

use rustix::io::ioctl_fionread;
use rustix::process::{Signal, getpid, kill_process};
use rustix::termios::{
    InputModes, LocalModes, OptionalActions, QueueSelector, SpecialCodeIndex, Termios, tcflush,
    tcgetattr, tcsetattr,
};

/// Every terminal passes on single keys here.
pub(crate) fn check_keys() -> io::Result<()> {
    Ok(())
}

/// Forgets everything that was typed until now.
pub fn forget_keys() -> io::Result<()> {
    tcflush(File::open("/dev/tty")?, QueueSelector::IFlush)?;
    Ok(())
}

/// Ends SLV like Ctrl+C does. So the terminal has to be back to normal before.
pub(super) fn interrupt() -> io::Error {
    let _ = kill_process(getpid(), Signal::INT);
    io::Error::other("interrupted")
}

/// Whether the terminal knows more than plain text.
pub(super) fn is_modern() -> bool {
    std::env::var_os("TERM").is_some_and(|term| term != "dumb")
}

pub(super) struct Terminal {
    file: File,
    before: Termios,
}

impl Terminal {
    /// From now on, every key arrives at once and as it is, even Ctrl+C, and nothing of that is visible.
    pub(super) fn hide(forgets_keys: bool) -> io::Result<Self> {
        let file = File::options().read(true).write(true).open("/dev/tty")?;
        let before = tcgetattr(&file)?;
        let mut modes = before.clone();
        modes.local_modes -=
            LocalModes::ECHO | LocalModes::ECHONL | LocalModes::ICANON | LocalModes::ISIG;
        modes.input_modes -= InputModes::ICRNL;
        modes.special_codes[SpecialCodeIndex::VMIN] = 1;
        modes.special_codes[SpecialCodeIndex::VTIME] = 0;
        let when = match forgets_keys {
            true => OptionalActions::Flush,
            false => OptionalActions::Now,
        };
        tcsetattr(&file, when, &modes)?;
        Ok(Self { file, before })
    }

    pub(super) fn show_again(&self) {
        let _ = tcsetattr(&self.file, OptionalActions::Now, &self.before);
    }

    pub(super) fn write(&self, text: &str) {
        let _ = (&self.file).write_all(text.as_bytes());
    }

    /// What is typed, as long as somebody wants to know it. The rest is for the next question or program.
    #[expect(
        clippy::unbuffered_bytes,
        reason = "a buffer would take more than somebody wants to know"
    )]
    pub(super) fn bytes(&self) -> impl Iterator<Item = io::Result<u8>> {
        (&self.file).bytes()
    }

    /// What was typed until now, without waiting for more.
    pub(super) fn typed(&self) -> Vec<u8> {
        let mut bytes = vec![0; self.waiting()];
        let length = match bytes.is_empty() {
            true => 0,
            false => (&self.file).read(&mut bytes).unwrap_or(0),
        };
        bytes.truncate(length);
        bytes
    }

    /// How many bytes nobody has read yet.
    pub(super) fn waiting(&self) -> usize {
        ioctl_fionread(&self.file).map_or(0, |waiting| waiting as usize)
    }
}
