//! Local HTTP API served by the hidden `slv web` command.
//!
//! Deferred gap: the experimental Go `slv web` API is intentionally not
//! implemented in the Rust port yet. The hidden CLI command is wired and
//! returns this clear error instead of failing silently.

#![forbid(unsafe_code)]

/// Start the HTTP API server on the requested port.
pub fn run(_port: u16) -> anyhow::Result<()> {
    anyhow::bail!("slv web is not implemented in the Rust port yet (Phase 5)")
}
