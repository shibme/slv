//! The web interface, `slv web`.
//!
//! It is only for the computer that it runs on. The browser shows names, and single values when the
//! user asks for them. Keys and passwords stay here, and everything between the two is encrypted.

#![forbid(unsafe_code)]

mod api;
mod browser;
mod channel;
mod page;
mod peer;
mod preferences;
mod server;
mod session;
mod shared;
mod terminal;
#[cfg(test)]
mod tests;

use crate::shared::Shared;
use crate::terminal::{Handle, Message};
use slv_core::commons::simple_path;
use slv_core::input;
use std::io::IsTerminal;
use std::sync::Arc;
use std::time::Duration;

pub struct Options {
    /// Without one, SLV takes the usual port or the next free one.
    pub port: Option<u16>,
    pub opens_browser: bool,
    /// After this time without use, the connection ends and SLV forgets the key.
    pub idle: Duration,
}

pub fn run(options: Options) -> Result<(), String> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return Err(
            "`slv web` needs a terminal, because it asks there before it lets a browser in"
                .to_string(),
        );
    }
    input::check_terminal()?;
    let folder = std::env::current_dir().map_err(|error| error.to_string())?;
    let folder = folder.canonicalize().map_or(folder, simple_path);
    let listener = server::listen(options.port)?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let (terminal, messages) = Handle::new();
    let shared = Shared::new(folder, port, options.idle, terminal);
    input::set_asker(Some(shared.asker.clone()));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let serving = Arc::clone(&shared);
    runtime.spawn(async move {
        if let Ok(listener) = tokio::net::TcpListener::from_std(listener) {
            server::serve(listener, serving).await;
        }
    });
    let open = |shared: &Arc<Shared>| {
        api::open_environment(shared);
        shared.terminal.tell(Message::Opened(api::who(shared)));
    };
    let result = terminal::run(&shared, &messages, options.opens_browser, open);
    input::set_asker(None);
    shared.forget();
    // The page gets to know that this is the end, and what still runs doesn't matter any more.
    runtime.block_on(async { tokio::time::sleep(Duration::from_millis(150)).await });
    runtime.shutdown_background();
    result
}
