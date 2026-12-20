//! Repository automation tasks for the Rust project.
//!
//! Run via `cargo xtask <command>` from the repository root.

#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("version") | None => {
            println!("slv-rs {}", slv_version());
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("unknown xtask command: {other}");
            eprintln!("usage: cargo xtask [version]");
            ExitCode::FAILURE
        }
    }
}

fn slv_version() -> String {
    std::env::var("SLV_VERSION").unwrap_or_else(|_| "777.77.77".to_string())
}
