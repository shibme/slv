//! Shared helpers for parity tests: output normalization and fixture loading.

#![forbid(unsafe_code)]

use regex::Regex;
use std::sync::OnceLock;

static RFC3339_RE: OnceLock<Regex> = OnceLock::new();
static ANSI_RE: OnceLock<Regex> = OnceLock::new();

/// Remove ANSI SGR/CSI escape sequences for terminal/CLI snapshot comparison.
pub fn strip_ansi(input: &str) -> String {
    let re = ANSI_RE.get_or_init(|| Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").expect("valid regex"));
    re.replace_all(input, "").into_owned()
}

/// Replace RFC3339 timestamps with a stable placeholder.
pub fn normalize_timestamps(input: &str) -> String {
    let re = RFC3339_RE.get_or_init(|| {
        Regex::new(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})")
            .expect("valid regex")
    });
    re.replace_all(input, "<TIMESTAMP>").into_owned()
}

/// Normalize CRLF to LF for cross-platform transcript comparison.
pub fn normalize_newlines(input: &str) -> String {
    input.replace("\r\n", "\n")
}

/// Apply the default transcript normalizations.
pub fn normalize_transcript(input: &str) -> String {
    let stripped = strip_ansi(input);
    let timestamps = normalize_timestamps(&stripped);
    normalize_newlines(&timestamps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_timestamps() {
        let raw = "\x1b[32mhello\x1b[0m 2026-12-17T22:00:00Z\r\n";
        assert_eq!(normalize_transcript(raw), "hello <TIMESTAMP>\n");
    }
}
