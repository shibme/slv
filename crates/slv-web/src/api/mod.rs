//! What the page can ask SLV for. The rules are the same as those of the commands, because both use
//! the same library.

mod environments;
mod files;
mod history;
mod profiles;
mod system;
mod vaults;
pub mod watch;

pub use environments::{InTerminal, open_environment};
pub use system::who;

use crate::page;
use crate::preferences;
use crate::shared::Shared;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slv_core::crypto::CryptoError;
use slv_core::environments::EnvironmentError;
use slv_core::envproviders::ProviderError;
use slv_core::notices;
use slv_core::profiles::ProfileError;
use slv_core::session::SessionError;
use slv_core::vaults::VaultError;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};

#[derive(Deserialize)]
struct Request {
    id: u64,
    action: String,
    #[serde(default)]
    with: Value,
    /// The page asks by itself, so this doesn't count as use.
    #[serde(default)]
    quiet: bool,
}

/// Why something didn't work. The page treats some kinds in a special way.
#[derive(Debug, Serialize)]
pub struct Failure {
    kind: &'static str,
    text: String,
}

type Outcome = Result<Value, Failure>;

impl Failure {
    fn new(kind: &'static str, text: impl Into<String>) -> Self {
        let text = text.into();
        Self { kind, text }
    }

    /// Somebody else has changed the file since the page has read it.
    fn changed() -> Self {
        Self::new(
            "changed",
            "The file has changed in the meantime, so nothing was overwritten. Look at it again.",
        )
    }

    /// The user doesn't want to, or didn't answer in the terminal.
    fn declined() -> Self {
        Self::new("declined", "Nothing has changed.")
    }

    /// There is no key that opens the vault.
    fn locked() -> Self {
        Self::new("locked", "Your environment can't open this vault.")
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self::new("error", text)
    }
}

impl From<&str> for Failure {
    fn from(text: &str) -> Self {
        Self::new("error", text)
    }
}

impl From<VaultError> for Failure {
    fn from(error: VaultError) -> Self {
        let kind = match &error {
            VaultError::Locked | VaultError::NotAccessible => return Self::locked(),
            VaultError::NotFound => "missing",
            _ => "error",
        };
        Self::new(kind, error.to_string())
    }
}

impl From<ProfileError> for Failure {
    fn from(error: ProfileError) -> Self {
        let kind = match &error {
            ProfileError::ExposedCredentials => "exposed",
            ProfileError::NoActiveProfileSet => "no-profile",
            _ => "error",
        };
        Self::new(kind, error.to_string())
    }
}

macro_rules! from_errors {
    ($($error:ty),*) => {
        $(impl From<$error> for Failure {
            fn from(error: $error) -> Self {
                Self::new("error", error.to_string())
            }
        })*
    };
}
from_errors!(
    CryptoError,
    EnvironmentError,
    ProviderError,
    SessionError,
    std::io::Error
);

/// Reads what the page wants, does it, and returns the messages for the page.
pub fn answer(shared: &Shared, request: &[u8]) -> Vec<Vec<u8>> {
    let request: Request = match serde_json::from_slice(request) {
        Ok(request) => request,
        Err(_) => return Vec::new(),
    };
    if !request.quiet {
        shared.touch();
    }
    let id = request.id;
    let run = || run(shared, &request.action, request.with);
    let result = catch_unwind(AssertUnwindSafe(run))
        .unwrap_or_else(|_| Err("Something went wrong inside of SLV. Please report that.".into()));
    let answer = match result {
        Ok(value) => json!({ "id": id, "ok": value }),
        Err(failure) => json!({ "id": id, "error": failure }),
    };
    let notices = notices::take().into_iter();
    let notices = notices.map(|text| json!({ "event": "notice", "text": text }));
    let messages = notices.chain([answer]);
    messages
        .map(|message| message.to_string().into_bytes())
        .collect()
}

fn run(shared: &Shared, action: &str, with: Value) -> Outcome {
    match action {
        "state" => system::state(shared),
        "active" => Ok(json!({ "left": shared.time_left().as_secs() })),
        "guide" => serde_json::from_str(&page::guide()).map_err(|e| e.to_string().into()),
        "end" => {
            shared.end(crate::shared::End::Finished);
            Ok(Value::Null)
        }
        // For a question in the terminal that nobody needs an answer to any more.
        "cancel" => {
            shared.terminal.tell(crate::terminal::Message::Withdraw);
            Ok(Value::Null)
        }
        "reset" => system::reset(shared),
        "preferences" => {
            preferences::save(&read(with)?);
            Ok(Value::Null)
        }

        "vaults" => vaults::list(shared),
        "vault" => vaults::open(shared, read(with)?),
        "vault.new" => vaults::create(shared, read(with)?),
        "vault.update" => vaults::update(shared, read(with)?),
        "vault.rename" => vaults::rename(shared, read(with)?),
        "vault.delete" => vaults::delete(shared, read(with)?),
        "vault.grant" => vaults::grant(shared, read(with)?),
        "vault.revoke" => vaults::revoke(shared, read(with)?),
        "vault.import" => vaults::import(shared, read(with)?),
        "vault.export" => vaults::export(shared, read(with)?),
        "vault.kubernetes" => vaults::take_kubernetes_secret(shared, read(with)?),
        "vault.ref" => vaults::reference(shared, read(with)?),
        "vault.deref" => vaults::dereference(shared, read(with)?),
        "history" => history::list(shared, read(with)?),
        "secret.show" => vaults::show(shared, read(with)?),
        "secret.copy" => vaults::copy(shared, read(with)?),
        "secret.put" => vaults::put(shared, read(with)?),
        "secret.remove" => vaults::remove(shared, read(with)?),
        "secret.restore" => history::restore(shared, read(with)?),
        "files" => files::list(shared, read(with)?),

        "environments" => environments::list(shared, read(with)?),
        "environment" => environments::details(shared, read(with)?),
        "environment.read" => environments::read_definition(shared, read(with)?),
        "environment.reveal" => environments::reveal(shared, read(with)?),
        "environment.new" => environments::create(shared, read(with)?),
        "environment.add" => environments::add(shared, read(with)?),
        "environment.edit" => environments::edit(shared, read(with)?),
        "environment.root" => environments::set_root(shared, read(with)?),
        "environment.remove" => environments::remove(shared, read(with)?),
        "environment.self" => environments::register(shared, read(with)?),
        "environment.open" => environments::open(shared),
        "cluster" => environments::cluster(shared, read(with)?),

        "profiles" => profiles::list(shared),
        "profile.new" => profiles::create(shared, read(with)?),
        "profile.use" => profiles::activate(shared, read(with)?),
        "profile.sync" => profiles::sync(shared, read(with)?),
        "profile.delete" => profiles::delete(shared, read(with)?),
        _ => Err(format!("SLV can't do {action:?}").into()),
    }
}

fn read<T: DeserializeOwned>(with: Value) -> Result<T, Failure> {
    serde_json::from_value(with)
        .map_err(|error| format!("The request is incomplete: {error}").into())
}

/// A path as people write it, with `~` for the home folder.
pub fn shown_path(path: &Path) -> String {
    let home = std::env::home_dir().filter(|home| !home.as_os_str().is_empty());
    match home.and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", with_slashes(&rest)),
        None => path.display().to_string(),
    }
}

/// The same path on every system, for the page.
fn with_slashes(path: &Path) -> String {
    let parts = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy());
    parts.collect::<Vec<_>>().join("/")
}

/// A place in the folder that SLV was started in, or below it. There is no way out of that, neither
/// with `..` nor through a link to another folder.
fn place(shared: &Shared, path: &str) -> Result<PathBuf, Failure> {
    let outside = || Failure::from("SLV only works in the folder that it was started in.");
    let mut place = shared.folder.clone();
    for part in path.split('/').filter(|_| !path.is_empty()) {
        let mut parts = Path::new(part).components();
        match (parts.next(), parts.next()) {
            (Some(Component::Normal(name)), None)
                // On Windows, that would lead to another folder.
                if name == part && !part.contains(['\\', ':']) && !part.contains(char::is_control) =>
            {
                place.push(name);
            }
            _ => return Err(outside()),
        }
    }
    // The folder may not exist yet, but then the one above it has to be inside.
    let above = place.ancestors().skip(1).find(|folder| folder.exists());
    match path.is_empty() || above.is_some_and(|folder| is_inside(shared, folder)) {
        true => Ok(place),
        false => Err(outside()),
    }
}

/// True for the folder itself and everything below it, wherever a path really leads.
fn is_inside(shared: &Shared, path: &Path) -> bool {
    let (path, own) = (path.canonicalize(), shared.folder.canonicalize());
    matches!((path, own), (Ok(path), Ok(own)) if path.starts_with(&own))
}
