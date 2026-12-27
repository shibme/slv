//! What the user should know, although nothing has failed. The library can't know how to show it:
//! the command line prints it, the TUI has a place for it on the screen.

use std::sync::Mutex;

static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn add(text: impl Into<String>) {
    let text = text.into();
    let mut pending = PENDING.lock().expect("notices lock");
    if !pending.contains(&text) {
        pending.push(text);
    }
}

/// Everything that wasn't shown yet.
pub fn take() -> Vec<String> {
    std::mem::take(&mut PENDING.lock().expect("notices lock"))
}
