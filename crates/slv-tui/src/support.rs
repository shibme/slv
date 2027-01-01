//! What SLV needs from the terminal, the clipboard, and the list of recent vaults.

use base64::Engine;
use ratatui::crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal;
use slv_core::commons;
use slv_core::config;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::{Command, Stdio};

/// Lets the terminal say which text was pasted, instead of sending it like single keys. The library
/// can't read that on Windows, so nothing changes there.
pub fn mark_pasted_text(out: &mut impl Write, on: bool) {
    if cfg!(not(windows)) {
        let _ = if on {
            execute!(out, EnableBracketedPaste)
        } else {
            execute!(out, DisableBracketedPaste)
        };
    }
}

/// Whether the terminal shows colors, and not the codes for them. A window on Windows only does that after a
/// program has asked for it.
#[cfg(windows)]
pub fn shows_colors() -> bool {
    ratatui::crossterm::ansi_support::supports_ansi()
}

#[cfg(not(windows))]
pub fn shows_colors() -> bool {
    true
}

/// How many characters fit into one line of the terminal, if it says so.
pub fn terminal_width() -> Option<usize> {
    let (width, _) = terminal::size().ok()?;
    (width > 0).then_some(width.into())
}

pub mod clipboard {
    use super::*;

    /// Without the help of the terminal. Returns whether it has worked.
    #[cfg(not(windows))]
    pub fn write_here(text: &str) -> bool {
        let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
            &[("pbcopy", &[])]
        } else {
            &[
                ("wl-copy", &[]),
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
            ]
        };
        for (cmd, args) in candidates {
            if let Ok(mut child) = Command::new(cmd)
                .args(*args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                if child.wait().is_ok_and(|status| status.success()) {
                    return true;
                }
            }
        }
        false
    }

    #[cfg(not(windows))]
    pub fn read() -> Option<String> {
        let (cmd, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
            ("pbpaste", &[])
        } else {
            ("xclip", &["-selection", "clipboard", "-o"])
        };
        let output = Command::new(cmd).args(args).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Windows also has the programs `clip` and `Get-Clipboard` for that. But they change letters
    /// like `ä`, and add a line break at the end.
    #[cfg(windows)]
    pub fn write_here(text: &str) -> bool {
        clipboard_win::set_clipboard_string(text).is_ok()
    }

    #[cfg(windows)]
    pub fn read() -> Option<String> {
        clipboard_win::get_clipboard_string().ok()
    }

    /// Returns whether there is a way to the clipboard. Not every terminal says if it has worked.
    pub fn write(text: &str) -> bool {
        write_here(text) || emit_osc52(text)
    }

    /// Asks the terminal to do it. That also works over SSH.
    pub fn emit_osc52(text: &str) -> bool {
        if !io::stderr().is_terminal() {
            return false;
        }
        let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        let mut seq = format!("\x1b]52;c;{encoded}\x07");
        if std::env::var("TMUX").is_ok_and(|v| !v.is_empty()) {
            seq = format!("\x1bPtmux;\x1b{seq}\x1b\\");
        }
        write!(io::stderr(), "{seq}").is_ok()
    }
}

pub mod recent {
    use super::*;
    pub const MAX_RECENT: usize = 5;

    pub fn default_path() -> Option<PathBuf> {
        Some(config::get_app_data_dir().ok()?.join("tui-recent.json"))
    }

    pub fn load_from(path: &Path) -> Vec<String> {
        let Ok(data) = fs::read_to_string(path) else {
            return Vec::new();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
            return Vec::new();
        };
        let Some(items) = value.get("recent").and_then(|v| v.as_array()) else {
            return Vec::new();
        };
        let mut seen = std::collections::BTreeSet::new();
        let mut out = Vec::new();
        for item in items {
            let Some(path) = item.as_str() else {
                continue;
            };
            // Older versions for Windows have not written them like people do.
            let path = commons::simple_path(path.into());
            let path_str = path.to_string_lossy().into_owned();
            if !path.is_file() || !seen.insert(path_str.clone()) {
                continue;
            }
            out.push(path_str);
            if out.len() >= MAX_RECENT {
                break;
            }
        }
        out
    }

    pub fn add_to(path: &Path, vault_path: &str) {
        let trimmed = vault_path.trim();
        if trimmed.is_empty() {
            return;
        }
        let path_buf =
            fs::canonicalize(trimmed).map_or_else(|_| PathBuf::from(trimmed), commons::simple_path);
        let path_str = path_buf.to_string_lossy().into_owned();
        if !path_buf.is_file() {
            return;
        }
        let list = load_from(path);
        let mut next = vec![path_str.clone()];
        for item in list {
            if item != path_str {
                next.push(item);
                if next.len() >= MAX_RECENT {
                    break;
                }
            }
        }
        let body = serde_json::json!({ "recent": next });
        if let Ok(text) = serde_json::to_string_pretty(&body) {
            if let Some(parent) = path.parent() {
                let _ = commons::create_private_dir(parent);
            }
            let _ = commons::write_private(path, text);
        }
    }
}
