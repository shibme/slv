//! What the connection, the terminal and the actions of the page have in common.

use crate::api::InTerminal;
use crate::channel::{Accepted, Channel, LinkKey, Unreadable};
use crate::preferences;
use crate::terminal::{Entry, Handle, Message, Question};
use slv_core::crypto::SecretKey;
use slv_core::environments::Environment;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::watch;

/// Why a connection is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// There is no link, or the page has another one.
    Unknown,
    /// Something arrived that nobody can read.
    Unreadable,
    /// One of the two wasn't the user.
    LinkUsedTwice,
    /// The user has said no in the terminal.
    Declined,
    /// The connection comes from a program of another user.
    Stranger,
    Idle,
    NewLink,
    /// The user has ended it in the page.
    Finished,
    /// SLV has ended.
    Quit,
    /// The page was closed or loaded again, or the connection broke.
    Gone,
}

impl End {
    /// The page explains the reason. It can't be encrypted, so there is only a number.
    pub fn code(self) -> u16 {
        match self {
            Self::Gone => 1000,
            Self::Unknown => 4001,
            Self::Unreadable => 4002,
            Self::LinkUsedTwice => 4003,
            Self::Declined => 4004,
            Self::Stranger => 4005,
            Self::Idle => 4006,
            Self::NewLink => 4007,
            Self::Finished => 4008,
            Self::Quit => 4009,
        }
    }
}

/// The key of the environment, as long as SLV may use it.
#[derive(Clone, Default)]
pub struct Access {
    pub key: Option<SecretKey>,
    /// Why there is no key, although there should be one.
    pub problem: Option<String>,
}

#[derive(Default)]
struct Gate {
    link: Option<LinkKey>,
    is_used: bool,
    session: Option<Session>,
}

struct Session {
    number: u64,
    /// Ends the connection.
    end: watch::Sender<Option<End>>,
}

/// A page that came with the key of the link.
pub struct Entered {
    pub accepted: Accepted,
    pub number: u64,
    /// Tells when somebody else wants the connection to end.
    pub ended: watch::Receiver<Option<End>>,
}

pub struct Shared {
    /// No other vaults than those in here and below exist for the page.
    pub folder: PathBuf,
    pub port: u16,
    pub idle: Duration,
    pub terminal: Handle,
    gate: Mutex<Gate>,
    sessions: AtomicU64,
    access: Mutex<Access>,
    last_use: Mutex<LastUse>,
    /// Only one action at a time changes files, and only one uses the profiles.
    files: Mutex<()>,
    profiles: Mutex<()>,
    /// By public key
    created: Mutex<BTreeMap<String, Created>>,
    /// The page shows the history of this vault, so it wants to know about new commits.
    watched_vault: Mutex<Option<String>>,
    pub asker: Arc<InTerminal>,
}

/// An environment that was made in this session. The page only gets its secrets if the user wants to
/// see them.
#[derive(Clone)]
pub struct Created {
    pub environment: Environment,
    pub secret_key: Option<String>,
}

/// The first clock stands still while the computer sleeps, and the second one can be changed.
struct LastUse(Instant, SystemTime);

impl LastUse {
    fn now() -> Self {
        Self(Instant::now(), SystemTime::now())
    }

    fn elapsed(&self) -> Duration {
        self.0.elapsed().max(self.1.elapsed().unwrap_or_default())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // If an action has failed badly, that is no reason to stop all others.
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

impl Shared {
    pub fn new(folder: PathBuf, port: u16, idle: Duration, terminal: Handle) -> Arc<Self> {
        Arc::new(Self {
            folder,
            port,
            idle,
            gate: Mutex::default(),
            sessions: AtomicU64::new(0),
            access: Mutex::default(),
            last_use: Mutex::new(LastUse::now()),
            files: Mutex::default(),
            profiles: Mutex::default(),
            created: Mutex::default(),
            watched_vault: Mutex::default(),
            asker: InTerminal::new(terminal.clone()),
            terminal,
        })
    }

    /// Makes a link that works once. Whoever is connected with the one before is not any more.
    pub fn new_link(&self) -> String {
        self.end(End::NewLink);
        self.touch();
        let key = LinkKey::new();
        let (key_text, mark) = (key.to_text(), preferences::mark());
        let link = format!("http://127.0.0.1:{}/#{key_text}{mark}", self.port);
        *lock(&self.gate) = Gate {
            link: Some(key),
            ..Gate::default()
        };
        link
    }

    /// Lets a page in that knows the key of the link, but only once.
    pub fn let_in(&self, first: &[u8], greeting: &[u8]) -> Result<Entered, End> {
        let mut gate = lock(&self.gate);
        let link = gate.link.as_ref().ok_or(End::Unknown)?;
        // With another key, it isn't readable either.
        let accepted = Channel::accept(link, first, greeting);
        let accepted = accepted.map_err(|Unreadable| End::Unknown)?;
        if gate.is_used {
            drop(gate);
            self.end(End::LinkUsedTwice);
            return Err(End::LinkUsedTwice);
        }
        let (end, ended) = watch::channel(None);
        let number = self.sessions.fetch_add(1, Ordering::Relaxed);
        gate.is_used = true;
        gate.session = Some(Session { number, end });
        Ok(Entered {
            accepted,
            number,
            ended,
        })
    }

    /// Ends the connection, if there is one, and makes the link worthless.
    pub fn end(&self, reason: End) {
        self.close(std::mem::take(&mut *lock(&self.gate)), reason);
    }

    /// The same after a connection has ended, unless there is a new link already.
    pub fn leave(&self, number: u64) {
        let mut gate = lock(&self.gate);
        if gate
            .session
            .as_ref()
            .is_some_and(|session| session.number == number)
        {
            let gate = std::mem::take(&mut *gate);
            self.close(gate, End::Gone);
        }
    }

    fn close(&self, gate: Gate, reason: End) {
        if let Some(session) = gate.session {
            let _ = session.end.send(Some(reason));
        }
        lock(&self.created).clear();
        *lock(&self.watched_vault) = None;
    }

    pub fn touch(&self) {
        *lock(&self.last_use) = LastUse::now();
    }

    pub fn time_left(&self) -> Duration {
        self.idle.saturating_sub(lock(&self.last_use).elapsed())
    }

    pub fn is_idle(&self) -> bool {
        self.time_left().is_zero()
    }

    pub fn access(&self) -> Access {
        lock(&self.access).clone()
    }

    pub fn set_access(&self, access: Access) {
        *lock(&self.access) = access;
    }

    /// Forgets the key of the environment.
    pub fn forget(&self) {
        self.set_access(Access::default());
        slv_core::session::forget();
    }

    pub fn files(&self) -> MutexGuard<'_, ()> {
        lock(&self.files)
    }

    pub fn profiles(&self) -> MutexGuard<'_, ()> {
        lock(&self.profiles)
    }

    pub fn keep(&self, created: Created) {
        let key = created.environment.public_key.clone();
        lock(&self.created).insert(key, created);
    }

    pub fn watch_repository_of(&self, vault_file: &str) {
        *lock(&self.watched_vault) = Some(vault_file.to_string());
    }

    pub fn watched_vault(&self) -> Option<String> {
        lock(&self.watched_vault).clone()
    }

    pub fn created(&self, public_key: &str) -> Option<Created> {
        lock(&self.created).get(public_key).cloned()
    }

    /// Ends SLV itself.
    pub fn quit(&self) {
        self.terminal.tell(Message::Quit);
    }

    /// Writes down in the terminal what has happened, and to what.
    pub fn log(&self, what: &'static str, name: impl Into<String>, place: impl Into<String>) {
        self.terminal.tell(Message::Happened(Entry::now(
            what,
            name.into(),
            place.into(),
        )));
    }

    /// Asks a question in the terminal and waits for the answer. Nothing comes back if the user
    /// doesn't want to answer, or if the page has gone.
    pub fn ask(&self, question: Question) -> Option<Vec<u8>> {
        self.terminal.ask(question)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeping_counts_as_time_without_use() {
        let hour = Duration::from_secs(3600);
        let asleep = LastUse(Instant::now(), SystemTime::now() - hour);
        assert!(asleep.elapsed() >= hour);
        // Somebody has set the clock back.
        let wrong = LastUse(Instant::now(), SystemTime::now() + hour);
        assert!(wrong.elapsed() < Duration::from_secs(60));
    }
}
