//! The place for a local web interface, which the hidden command `slv web` would open. Versions
//! written in Go had an experimental one. Until there is a new one, the command only says so.

#![forbid(unsafe_code)]

/// Start the HTTP API server on the requested port.
pub fn run(_port: u16) -> anyhow::Result<()> {
    anyhow::bail!(
        "there is no web interface in this version of SLV. Use `slv tui` for one in the terminal"
    )
}
