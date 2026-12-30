//! What has happened to a vault, from the Git repository that it is in.
//!
//! A vault only knows its present. But every commit has a complete copy of the file, so the
//! difference between two of them shows what somebody has done. That takes neither a key nor an
//! installed Git, and it starts no program, whatever the settings of the repository say.
//!
//! Whoever makes a commit chooses its name and date, so nothing here is a proof.

use crate::crypto::{PublicKey, SealedSecret, SecretKey, WrappedKey};
use crate::keystore::shell_quote;
use crate::profiles;
use crate::vaults::{Vault, VaultError, is_vault_file_name};
use chrono::{DateTime, Duration, FixedOffset, Offset, TimeZone, Utc};
use git2::{Delta, ErrorCode, Mailmap, ObjectType, Oid, Repository, TreeWalkMode, TreeWalkResult};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Instant;

/// Nobody has a vault of this size, and reading it could take all the memory.
const MAX_FILE_SIZE: usize = 64 << 20;

/// A vault that is in a Git repository.
pub struct VaultRepository {
    git: Repository,
    /// The top folder, which has the working copies of all files.
    folder: PathBuf,
    /// The vault inside of that folder, with `/` on every system.
    path: String,
    vault_file: String,
    /// It takes time to read the history, so that happens only once.
    known: OnceCell<Arc<History>>,
}

/// What has happened to a vault.
pub struct History {
    /// The newest one comes first.
    pub entries: Vec<Entry>,
    /// Why older entries may be missing.
    pub gap: Option<Gap>,
    /// Where the vault has been, with its current place first.
    paths: Vec<String>,
    /// Every key that the vault has had, with everything that opens it.
    keys: Vec<(String, BTreeSet<String>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// The repository was cloned without its older commits.
    Shallow,
    /// Something isn't on this computer, because it was left out of the clone or is damaged.
    Missing,
    /// There are too many commits for the time that was given.
    Time,
}

#[derive(Clone)]
pub struct Entry {
    /// Nothing for changes that aren't committed yet.
    pub commit: Option<Commit>,
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    /// As much of it as Git needs to find the commit.
    pub short_id: String,
    pub author: String,
    pub email: String,
    pub date: DateTime<FixedOffset>,
    pub message: String,
}

#[derive(Clone)]
pub struct Change {
    pub event: Event,
    /// The short ID of a merge that has dropped this, because another branch had something else.
    pub lost_in: Option<String>,
}

#[derive(Clone)]
pub enum Event {
    /// The vault is new.
    Created,
    /// The file was gone for a while. The other changes are those since then.
    Returned,
    Deleted,
    Moved {
        from: String,
    },
    /// Nobody can tell what the file was like, for this reason.
    Unreadable(String),
    /// It has changed, but nobody can tell how, because the version before is out of reach.
    Unknown(String),
    /// The vault has a new key, and all its values are encrypted again. That happens when somebody
    /// loses access.
    NewKey,
    Setting {
        setting: Setting,
        value: String,
    },
    Access {
        reader: PublicKey,
        is_given: bool,
    },
    Item(ItemChange),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Setting {
    Name,
    Namespace,
    Type,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemChange {
    pub name: String,
    pub kind: ItemChangeKind,
    /// The commit that still has the value, which for a removed item is the one before. Nothing if
    /// the value isn't committed yet.
    pub commit: Option<String>,
    /// The value itself, if it isn't encrypted.
    pub plaintext: Option<String>,
    /// Whether the vault has this value today.
    pub is_current: bool,
    /// The short ID of an older commit with the same value.
    pub same_as: Option<String>,
    /// The number of the vault key that opens the value.
    key: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemChangeKind {
    Added,
    Changed,
    Removed,
    /// It was plain text before.
    Encrypted,
    /// It is plain text now.
    Decrypted,
}

impl Gap {
    /// What is missing and why.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Shallow => {
                "older changes are missing, because the repository was cloned without them"
            }
            Self::Missing => {
                "some versions of the vault are missing, because they were left out when the \
                 repository was cloned"
            }
            Self::Time => "older changes are missing, because the repository has very many of them",
        }
    }

    /// The command that gets or shows the rest.
    pub fn remedy(self, vault_file: &str) -> String {
        let vault_file = shell_quote(vault_file);
        match self {
            Self::Shallow => "git fetch --unshallow".to_string(),
            Self::Missing => format!("git log -p -- {vault_file}"),
            Self::Time => format!("slv vault history -v {vault_file}"),
        }
    }

    pub fn explain(self, vault_file: &str) -> String {
        let effect = match self {
            Self::Time => "shows all",
            Self::Shallow | Self::Missing => "gets them",
        };
        let (reason, remedy) = (self.reason(), self.remedy(vault_file));
        format!("{reason}. This command {effect}: {remedy}")
    }
}

/// What the readers of a vault are called.
pub struct Names(Vec<(PublicKey, Option<String>)>);

impl Names {
    /// Looks them up on this computer, along with those that have left the profile.
    pub fn of(readers: Vec<PublicKey>) -> Self {
        let envs = profiles::find_known_envs(&readers).into_iter();
        let names = envs.map(|env| {
            let env = env?;
            let mut names = [env.name, env.email].into_iter();
            names.find(|name| !name.is_empty())
        });
        Self(readers.iter().cloned().zip(names).collect())
    }

    /// Without any names.
    pub fn unknown() -> Self {
        Self(Vec::new())
    }

    pub fn find(&self, reader: &PublicKey) -> Option<&String> {
        let mut known = self.0.iter();
        let found = known.find(|(key, _)| key.has_same_owner(reader))?;
        found.1.as_ref()
    }

    /// The name, or else the beginning of the key.
    pub fn name_of(&self, reader: &PublicKey) -> String {
        self.find(reader).cloned().unwrap_or_else(|| {
            let key = reader.to_slv_string().unwrap_or_default();
            key.chars().take(20).chain("...".chars()).collect()
        })
    }
}

impl Commit {
    /// The first line of the message.
    pub fn title(&self) -> &str {
        self.message.lines().next().unwrap_or("")
    }
}

impl Setting {
    const ALL: [Self; 3] = [Self::Name, Self::Namespace, Self::Type];

    fn of(self, vault: &Vault) -> String {
        match self {
            Self::Name => vault.name(),
            Self::Namespace => vault.namespace(),
            Self::Type => vault.vault_type.clone(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Namespace => "Namespace",
            Self::Type => "Type",
        }
    }
}

impl Change {
    /// What has happened, such as `Added` or `Access for`.
    pub fn label(&self) -> String {
        let label = match &self.event {
            Event::Created => "Created",
            Event::Returned => "Brought back",
            Event::Deleted => "Deleted",
            Event::Moved { .. } => "Moved from",
            Event::Unreadable(_) => "Can't be read",
            Event::Unknown(_) => "The version before can't be read",
            Event::NewKey => "New key for the vault",
            Event::Setting { setting, .. } => setting.label(),
            Event::Access { is_given: true, .. } => "Access for",
            Event::Access { .. } => "No more access for",
            Event::Item(item) => item.kind.label(),
        };
        match &self.lost_in {
            Some(merge) => format!("Lost in the merge {merge}: {label}"),
            None => label.to_string(),
        }
    }

    /// The secret, the reader, or whatever else this is about.
    pub fn subject(&self, names: &Names) -> Option<String> {
        Some(match &self.event {
            Event::Moved { from } => from.clone(),
            Event::Unreadable(reason) | Event::Unknown(reason) => reason.clone(),
            Event::Setting { value, .. } if value.is_empty() => "none".to_string(),
            Event::Setting { value, .. } => value.clone(),
            Event::Access { reader, .. } => names.name_of(reader),
            Event::Item(item) => match &item.same_as {
                Some(commit) => format!("{} (as in {commit})", item.name),
                None => item.name.clone(),
            },
            Event::Created | Event::Returned | Event::Deleted | Event::NewKey => return None,
        })
    }
}

impl ItemChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Added => "Added",
            Self::Changed => "Changed",
            Self::Removed => "Removed",
            Self::Encrypted => "Encrypted",
            Self::Decrypted => "Plain text now",
        }
    }
}

impl Entry {
    /// The changes as people see them: first the vault, then its readers and its items, by name.
    pub fn in_order(&self, names: &Names) -> Vec<&Change> {
        let mut changes: Vec<&Change> = self.changes.iter().collect();
        changes.sort_by_cached_key(|change| {
            let is_lost = change.lost_in.is_some();
            match &change.event {
                Event::Access { is_given, .. } => {
                    (1, Some(!is_given), None, is_lost, change.subject(names))
                }
                Event::Item(item) => (2, None, Some(item.kind), is_lost, change.subject(names)),
                _ => (0, None, None, is_lost, None),
            }
        });
        changes
    }

    /// What has happened, in short lines such as `Added: A, B`.
    pub fn summary(&self, names: &Names) -> Vec<String> {
        let mut lines: Vec<(String, Vec<String>)> = Vec::new();
        for change in self.in_order(names) {
            let (label, subject) = (change.label(), change.subject(names));
            match lines.last_mut() {
                Some((last, subjects)) if *last == label => subjects.extend(subject),
                _ => lines.push((label, Vec::from_iter(subject))),
            }
        }
        let lines = lines
            .into_iter()
            .map(|(label, subjects)| match subjects.is_empty() {
                true => label,
                false => format!("{label}: {}", subjects.join(", ")),
            });
        lines.collect()
    }

    pub fn item(&self, name: &str) -> Option<&ItemChange> {
        let mut items = self.items();
        items.find(|item| item.name == name)
    }

    pub fn items(&self) -> impl Iterator<Item = &ItemChange> {
        self.changes
            .iter()
            .filter_map(|change| match &change.event {
                Event::Item(item) => Some(item),
                _ => None,
            })
    }
}

impl History {
    /// Only the changes of one item.
    pub fn of_item(&self, name: &str) -> Vec<Entry> {
        let entries = self.entries.iter().filter_map(|entry| {
            let is_wanted = |event: &Event| matches!(event, Event::Item(item) if item.name == name);
            let change = entry
                .changes
                .iter()
                .find(|change| is_wanted(&change.event))?;
            Some(Entry {
                commit: entry.commit.clone(),
                changes: vec![change.clone()],
            })
        });
        entries.collect()
    }

    /// Whether the value of today isn't in any commit, so that nobody can get it back.
    pub fn is_only_in_file(&self, name: &str) -> bool {
        let newest = self.entries.first().filter(|entry| entry.commit.is_none());
        let change = newest.and_then(|entry| entry.item(name));
        change.is_some_and(|item| item.kind != ItemChangeKind::Removed && item.same_as.is_none())
    }

    /// The entry that has led to the value of today, for every item where that is known.
    pub fn last_changes(&self) -> BTreeMap<&str, &Entry> {
        let mut last_changes = BTreeMap::new();
        for entry in &self.entries {
            for change in entry
                .changes
                .iter()
                .filter(|change| change.lost_in.is_none())
            {
                if let Event::Item(item) = &change.event
                    && item.is_current
                {
                    last_changes.entry(&*item.name).or_insert(entry);
                }
            }
        }
        last_changes
    }

    /// Everybody whose access has changed at some time.
    pub fn readers(&self) -> Vec<PublicKey> {
        let changes = self.entries.iter().flat_map(|entry| &entry.changes);
        let readers = changes.filter_map(|change| match &change.event {
            Event::Access { reader, .. } => Some((reader.owner()?, reader.clone())),
            _ => None,
        });
        readers.collect::<BTreeMap<_, _>>().into_values().collect()
    }

    /// Whether somebody can open the value of a change.
    pub fn is_readable_by(&self, item: &ItemChange, reader: &PublicKey) -> bool {
        let is_reader = |wrapped_key: &String| {
            let owner =
                WrappedKey::from_string(wrapped_key).and_then(|key| key.encrypted_by_public_key());
            owner.is_ok_and(|owner| owner.has_same_owner(reader))
        };
        item.plaintext.is_some() || self.keys[item.key].1.iter().any(is_reader)
    }

    /// Whether the value of a change can come back into a vault without any key, because it isn't
    /// encrypted, or because the vault still has the key that opens it.
    pub fn fits(&self, item: &ItemChange, vault: &Vault) -> bool {
        item.plaintext.is_some() || self.keys[item.key].0 == vault.spec.config.public_key
    }

    fn former_readers(&self, old: &Vault, today: &Vault) -> Vec<PublicKey> {
        let mut former: BTreeMap<Vec<u8>, PublicKey> = BTreeMap::new();
        let known = self.wrapped_keys(&old.spec.config.public_key);
        for wrapped_key in known.chain(&old.spec.config.wrapped_keys) {
            former.extend(reader_of(wrapped_key));
        }
        for owner in readers_of(today).keys() {
            former.remove(owner);
        }
        former.into_values().collect()
    }

    /// Whoever could read one version of the vault can read all others with the same key.
    fn unlock(&self, old: &Vault, secret_key: &SecretKey) -> Result<(), VaultError> {
        old.unlock_with(self.wrapped_keys(&old.spec.config.public_key), secret_key)
    }

    fn wrapped_keys(&self, vault_key: &str) -> impl Iterator<Item = &String> {
        let known = self.keys.iter().find(|(key, _)| key == vault_key);
        known.into_iter().flat_map(|(_, wrapped_keys)| wrapped_keys)
    }
}

impl VaultRepository {
    /// The repository of a vault that has to be in one.
    pub fn of(vault_file: &str) -> Result<Self, VaultError> {
        let is_url = vault_file.starts_with("http://") || vault_file.starts_with("https://");
        Self::find(vault_file)?.ok_or(match is_url || Path::new(vault_file).exists() {
            true => VaultError::NoHistory,
            false => VaultError::NotFound,
        })
    }

    /// Finds the repository of a vault, which may be deleted by now. Returns nothing if there is
    /// none.
    pub fn find(vault_file: &str) -> Result<Option<Self>, VaultError> {
        if vault_file.starts_with("http://") || vault_file.starts_with("https://") {
            return Ok(None);
        }
        let Some((file, folder)) = real_path(Path::new(vault_file)) else {
            return Ok(None);
        };
        let git = match Repository::discover(&folder) {
            Ok(git) => git,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
            Err(error) if error.code() == ErrorCode::Owner => {
                return Err(VaultError::Message(format!(
                    "{}. If you trust it, use: git config --global --add safe.directory FOLDER",
                    error.message()
                )));
            }
            Err(error) => return Err(git_error(error)),
        };
        let top = git.workdir().and_then(|top| fs::canonicalize(top).ok());
        let Some(folder) = top.map(simple_path) else {
            return Ok(None);
        };
        let Ok(path) = file.strip_prefix(&folder) else {
            return Ok(None);
        };
        let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
        let mut repository = Self {
            path: parts.join("/"),
            git,
            folder,
            vault_file: vault_file.to_string(),
            known: OnceCell::new(),
        };
        repository.use_name_in_git();
        Ok(Some(repository))
    }

    /// If upper and lower case don't matter on a disk, a file can have another name in Git.
    fn use_name_in_git(&mut self) {
        let head = self.head().ok().flatten();
        if head.is_some_and(|head| matches!(find_file(&self.git, &head, &self.path), Ok(Some(_)))) {
            return;
        }
        let index = self.git.index().ok();
        let entry = index.and_then(|index| index.get_path(Path::new(&self.path), 0));
        if let Some(name) = entry.and_then(|entry| String::from_utf8(entry.path).ok()) {
            self.path = name;
        }
    }

    /// The newest commit, if there is one yet.
    fn head(&self) -> Result<Option<git2::Commit<'_>>, git2::Error> {
        match self.git.head().and_then(|head| head.peel_to_commit()) {
            Ok(commit) => Ok(Some(commit)),
            Err(error) if error.code() == ErrorCode::UnbornBranch => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Reads the whole history, or what is possible in the given time. After that, everything else
    /// uses what is known then.
    ///
    /// Without a key, one thing stays unknown: when a vault gets a new key, all its values are
    /// encrypted again, and those that were changed just before look like the others.
    pub fn history(
        &self,
        patience: Option<std::time::Duration>,
        secret_key: Option<&SecretKey>,
    ) -> Result<Arc<History>, VaultError> {
        if let Some(known) = self.known.get() {
            return Ok(Arc::clone(known));
        }
        let deadline = patience.map(|patience| Instant::now() + patience);
        let walk = Walk::new(self, deadline, secret_key);
        let history = walk.run().map_err(git_error)?;
        let is_known = !history.entries.is_empty() || history.gap.is_some();
        match is_known || Path::new(&self.vault_file).exists() {
            true => Ok(Arc::clone(self.known.get_or_init(|| Arc::new(history)))),
            false => Err(VaultError::NotFound),
        }
    }

    /// The vault as it was at a commit, which can also be a tag, a branch, or anything else that
    /// Git takes for one. It can be read, but not changed.
    pub fn vault_at(&self, revision: &str) -> Result<Vault, VaultError> {
        let message = |text: String| VaultError::Message(text);
        let object = self.git.revparse_single(revision);
        let commit = object.and_then(|object| object.peel_to_commit());
        let commit = commit.map_err(|error| match error.code() {
            ErrorCode::Ambiguous => message(format!("more than one commit fits to {revision}")),
            _ => message(format!("there is no commit {revision} in this repository")),
        })?;
        let mut file = find_file(&self.git, &commit, &self.path).map_err(git_error)?;
        if file.is_none() {
            // The vault may have been in another place at that time.
            let history = self.history(None, None)?;
            let mut places = history.paths.iter();
            file = places.find_map(|path| {
                let file = find_file(&self.git, &commit, path).ok()??;
                let vault = read_version(&self.git, file).ok()?.vault.ok()?;
                let is_known = |(key, _): &(String, _)| *key == vault.spec.config.public_key;
                history.keys.iter().any(is_known).then_some(file)
            });
        }
        let file = file.ok_or_else(|| message(format!("there was no such vault at {revision}")))?;
        let version = read_version(&self.git, file).map_err(git_error)?;
        let mut vault = version.vault.map_err(|problem| {
            message(format!("the vault of {revision} can't be read: {problem}"))
        })?;
        vault.set_path(&self.vault_file);
        Ok(vault)
    }

    /// Everybody who may still know one of these old values, although they can't read the vault of
    /// today.
    pub fn former_readers(
        &self,
        old: &Vault,
        names: &[String],
        today: &Vault,
    ) -> Result<Vec<PublicKey>, VaultError> {
        let is_secret = |name: &String| old.get(name).is_ok_and(|item| !item.is_plaintext());
        match names.iter().any(is_secret) {
            true => Ok(self.history(None, None)?.former_readers(old, today)),
            false => Ok(Vec::new()),
        }
    }

    /// Opens an old version with the key of an environment, which may have got access only later,
    /// or have it no more today.
    pub fn unlock(&self, old: &Vault, secret_key: &SecretKey) -> Result<(), VaultError> {
        match old.unlock_with(&old.spec.config.wrapped_keys, secret_key) {
            Err(VaultError::NotAccessible) => self.history(None, None)?.unlock(old, secret_key),
            result => result,
        }
    }
}

/// The newest commit of the repository that a file is in, to notice when there is another one.
pub fn newest_commit(file: &str) -> Option<String> {
    let git = Repository::discover(Path::new(file).parent()?).ok()?;
    let commit = git.head().ok()?.target()?;
    Some(commit.to_string())
}

/// Shows the versions of a file from the newest to the oldest one, as long as that is wanted.
pub(crate) fn visit_versions(
    folder: &Path,
    name: &str,
    mut wants_more: impl FnMut(&[u8]) -> bool,
) -> Result<(), git2::Error> {
    let git = Repository::open(folder)?;
    let mut commits = git.revwalk()?;
    commits.push_head()?;
    let mut seen = HashSet::new();
    for commit in commits {
        if let Some(file) = find_file(&git, &git.find_commit(commit?)?, name)?
            && seen.insert(file)
            && !wants_more(git.find_blob(file)?.content())
        {
            break;
        }
    }
    Ok(())
}

fn git_error(error: git2::Error) -> VaultError {
    VaultError::Message(match error.code() {
        ErrorCode::NotFound => format!("the Git repository isn't complete: {}", error.message()),
        _ => format!("the Git repository can't be read: {}", error.message()),
    })
}

/// The place of a file without any links, and the innermost of its folders that exists.
fn real_path(file: &Path) -> Option<(PathBuf, PathBuf)> {
    let file = std::path::absolute(file).ok()?;
    let mut places = file.ancestors();
    let (place, real) = places.find_map(|place| Some((place, fs::canonicalize(place).ok()?)))?;
    let real = simple_path(real);
    if place == file {
        return Some((real.clone(), real.parent()?.to_path_buf()));
    }
    let missing = file.strip_prefix(place).ok()?;
    Some((real.join(missing), real))
}

/// Windows has a second way to write a path, which starts with `\\?\` and is only for programs
/// that ask for it.
fn simple_path(path: PathBuf) -> PathBuf {
    let text = path.to_str().unwrap_or("");
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(simple) => PathBuf::from(simple),
        None => path,
    }
}

/// Finds a file in a commit.
fn find_file(
    git: &Repository,
    commit: &git2::Commit<'_>,
    path: &str,
) -> Result<Option<Oid>, git2::Error> {
    let mut folder = commit.tree()?;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        let Some(entry) = folder.get_name(part) else {
            return Ok(None);
        };
        let is_folder = entry.kind() == Some(ObjectType::Tree);
        if parts.peek().is_none() {
            return Ok((!is_folder).then(|| entry.id()));
        }
        if !is_folder {
            return Ok(None);
        }
        let inner = entry.id();
        drop(entry);
        folder = git.find_tree(inner)?;
    }
    Ok(None)
}

/// The file as it was at some time.
struct Version {
    vault: Result<Vault, String>,
    /// Whether the content isn't on this computer.
    is_missing: bool,
    /// Only merges need this.
    parts: OnceCell<HashMap<Part, Fingerprint>>,
}

impl Version {
    fn unreadable(reason: &str, is_missing: bool) -> Self {
        Self {
            vault: Err(reason.to_string()),
            is_missing,
            parts: OnceCell::new(),
        }
    }

    fn new(content: &[u8]) -> Self {
        let has_conflict = content.starts_with(b"<<<<<<< ")
            || content.windows(9).any(|part| part == b"\n<<<<<<< ");
        Self {
            vault: Vault::from_old_file(content).map_err(|error| match has_conflict {
                true => "a merge conflict isn't solved in it".to_string(),
                false => error.to_string(),
            }),
            is_missing: false,
            parts: OnceCell::new(),
        }
    }

    /// Everything that the vault consists of. That is nothing if it can't be read.
    fn parts(&self) -> &HashMap<Part, Fingerprint> {
        self.parts.get_or_init(|| {
            let Ok(vault) = &self.vault else {
                return HashMap::new();
            };
            let key = (Part::Key, fingerprint(&vault.spec.config.public_key));
            let settings = Setting::ALL
                .map(|setting| (Part::Setting(setting), fingerprint(&setting.of(vault))));
            let readers = readers_of(vault).into_keys();
            let readers = readers.map(|owner| (Part::Reader(owner), Fingerprint::default()));
            let items = vault.spec.data.iter();
            let items = items.map(|(name, value)| (Part::Item(name.clone()), fingerprint(value)));
            let parts = [key].into_iter().chain(settings);
            parts.chain(readers).chain(items).collect()
        })
    }

    /// A vault keeps its key if it moves, and its name and age if somebody loses access.
    fn is_same_vault(&self, other: &Version) -> bool {
        let (Ok(own), Ok(other)) = (&self.vault, &other.vault) else {
            return false;
        };
        let created_at = |vault: &Vault| vault.metadata.get("creationTimestamp").cloned();
        let has_age = created_at(own).is_some_and(|time| time != Value::Null);
        own.spec.config.public_key == other.spec.config.public_key
            || (has_age && created_at(own) == created_at(other) && own.name() == other.name())
    }
}

fn read_version(git: &Repository, file: Oid) -> Result<Version, git2::Error> {
    let header = git.odb()?.read_header(file);
    let content = header.and_then(|(size, _)| match size <= MAX_FILE_SIZE {
        true => git.find_blob(file).map(Some),
        false => Ok(None),
    });
    match content {
        Ok(Some(content)) => Ok(Version::new(content.content())),
        Ok(None) => Ok(Version::unreadable("the file is too large", false)),
        Err(error) if error.code() == ErrorCode::NotFound => {
            let reason = "the content isn't on this computer";
            Ok(Version::unreadable(reason, true))
        }
        Err(error) => Err(error),
    }
}

fn short_id(commit: &git2::Commit<'_>) -> String {
    let short_id = commit.as_object().short_id().ok();
    let short_id = short_id.and_then(|id| Some(id.as_str().ok()?.to_string()));
    short_id.unwrap_or_else(|| commit.id().to_string())
}

fn reader_of(wrapped_key: &str) -> Option<(Vec<u8>, PublicKey)> {
    let reader = WrappedKey::from_string(wrapped_key).ok()?;
    let reader = reader.encrypted_by_public_key().ok()?;
    Some((reader.owner()?, reader))
}

/// An environment counts only once, even if it has access with both of its keys.
fn readers_of(vault: &Vault) -> BTreeMap<Vec<u8>, PublicKey> {
    let wrapped_keys = vault.spec.config.wrapped_keys.iter();
    wrapped_keys.filter_map(|key| reader_of(key)).collect()
}

/// When a vault gets a new key, all values are encrypted again within a moment. Everything that is
/// encrypted after this time was changed by somebody.
fn end_of_new_encryption(vault: &Vault) -> Option<DateTime<Utc>> {
    let wrapped_keys = vault.spec.config.wrapped_keys.iter();
    let times = wrapped_keys.filter_map(|key| WrappedKey::from_string(key).ok());
    // The time has whole seconds, and a slow computer needs one for 500 values.
    let seconds = 2 + vault.spec.data.len() / 500;
    let duration = Duration::seconds(i64::try_from(seconds).ok()?);
    Some(times.map(|key| key.encrypted_at()).min()? + duration)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Relation {
    /// Not even the encrypted text is different.
    Same,
    /// The value was encrypted again.
    SameValue,
    Different,
}

/// Compares an item of two versions, as far as that is possible.
fn compare_items(name: &str, new: &Vault, old: &Vault) -> Relation {
    let (Some(new_text), Some(old_text)) = (new.spec.data.get(name), old.spec.data.get(name))
    else {
        return Relation::Different;
    };
    if new_text == old_text {
        return Relation::Same;
    }
    let sealed = |text| SealedSecret::from_string(text).ok();
    let (Some(new_item), Some(old_item)) = (sealed(new_text), sealed(old_text)) else {
        return Relation::Different;
    };
    let (new_hash, old_hash) = (new_item.hash(), old_item.hash());
    let vault_key = &new.spec.config.public_key;
    let is_same = if !new_hash.is_empty() && !old_hash.is_empty() {
        new_hash == old_hash
    } else if *vault_key == old.spec.config.public_key {
        // Somebody has written it, even if it was the same value.
        false
    } else if let (Ok(new), Ok(old)) = (new.get_value(name), old.get_value(name)) {
        new == old
    } else {
        PublicKey::from_string(vault_key).is_ok_and(|key| new_item.is_encrypted_by(&key))
            && end_of_new_encryption(new).is_some_and(|end| new_item.encrypted_at() < end)
    };
    match is_same {
        true => Relation::SameValue,
        false => Relation::Different,
    }
}

/// The parts of a vault that a merge can take from one branch or another.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Part {
    Key,
    Setting(Setting),
    Reader(Vec<u8>),
    Item(String),
}

impl Part {
    fn of(event: &Event) -> Option<Self> {
        Some(match event {
            Event::NewKey => Self::Key,
            Event::Setting { setting, .. } => Self::Setting(*setting),
            Event::Access { reader, .. } => Self::Reader(reader.owner()?),
            Event::Item(item) => Self::Item(item.name.clone()),
            _ => return None,
        })
    }
}

/// What the vault of today doesn't have from a branch, each with the merge that has dropped it.
type Lost = BTreeMap<Part, String>;

type Fingerprint = [u8; 32];

/// Stands for a text that is too long to keep it.
fn fingerprint(text: &str) -> Fingerprint {
    Sha256::digest(text).into()
}

/// Adds everything that a merge hasn't taken from one of its parents, because it was different in
/// another one. Whether anybody has worked on it there will only turn out further back.
fn find_lost(
    merge: &git2::Commit<'_>,
    version: &Version,
    old: &Rc<Version>,
    parents: &[Rc<Version>],
    lost: &mut Lost,
) {
    if version.vault.is_err() || old.vault.is_err() {
        return;
    }
    let merge = short_id(merge);
    for part in version.parts().keys().chain(old.parts().keys()) {
        let value = version.parts().get(part);
        let is_taken_from = |other: &Rc<Version>| other.parts().get(part) == value;
        if old.parts().get(part) != value && parents.iter().any(is_taken_from) {
            lost.insert(part.clone(), merge.clone());
        }
    }
}

/// A commit whose parents have to be compared with it.
struct Step<'a> {
    commit: git2::Commit<'a>,
    number: usize,
    /// The number of the path that the vault has here.
    path: usize,
    /// The vault in this commit. Nothing if this one has deleted it.
    vault: Option<(Oid, Rc<Version>)>,
}

impl Step<'_> {
    /// The newest commit comes first, as in Git.
    fn order(&self) -> (i64, Reverse<usize>) {
        (self.commit.time().seconds(), Reverse(self.number))
    }
}

impl Ord for Step<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.order().cmp(&other.order())
    }
}

impl PartialOrd for Step<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Step<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.order() == other.order()
    }
}

impl Eq for Step<'_> {}

/// The version before a change, and the commit that has it.
#[derive(Clone)]
struct Before {
    commit: Oid,
    version: Rc<Version>,
}

/// Goes from the file of today through the commits, always from the newest one to its parents.
struct Walk<'a> {
    repository: &'a VaultRepository,
    git: &'a Repository,
    mailmap: Option<Mailmap>,
    /// The oldest commits of a clone that isn't complete.
    borders: HashSet<Oid>,
    deadline: Option<Instant>,
    secret_key: Option<&'a SecretKey>,
    steps: BinaryHeap<Step<'a>>,
    steps_so_far: usize,
    seen: HashSet<(Oid, usize)>,
    /// What was dropped on the way to the commits that come next.
    lost: HashMap<(Oid, usize), Lost>,
    /// Branches often have the same version of the vault.
    versions: HashMap<Oid, Weak<Version>>,
    /// The items of today. If one was only encrypted again, this is what it was before.
    today: HashMap<String, Fingerprint>,
    /// Where a value was seen last, by its entry and its change.
    seen_values: HashMap<(String, Fingerprint), (usize, usize)>,
    history: History,
}

impl<'a> Walk<'a> {
    fn new(
        repository: &'a VaultRepository,
        deadline: Option<Instant>,
        secret_key: Option<&'a SecretKey>,
    ) -> Self {
        let git = &repository.git;
        let borders = fs::read_to_string(git.commondir().join("shallow")).unwrap_or_default();
        Self {
            repository,
            git,
            mailmap: git.mailmap().ok(),
            borders: borders.lines().flat_map(Oid::from_str).collect(),
            deadline,
            secret_key,
            steps: BinaryHeap::new(),
            steps_so_far: 0,
            seen: HashSet::new(),
            lost: HashMap::new(),
            versions: HashMap::new(),
            today: HashMap::new(),
            seen_values: HashMap::new(),
            history: History {
                entries: Vec::new(),
                gap: None,
                paths: vec![repository.path.clone()],
                keys: Vec::new(),
            },
        }
    }

    fn is_late(&self) -> bool {
        self.deadline.is_some_and(|end| Instant::now() >= end)
    }

    fn run(mut self) -> Result<History, git2::Error> {
        let head = self.repository.head()?;
        let today = match fs::read(&self.repository.vault_file) {
            Ok(content) => {
                let file = Oid::hash_object(ObjectType::Blob, &content)?;
                let version = Rc::new(Version::new(&content));
                self.remember_keys(&version);
                if let Ok(vault) = &version.vault {
                    let items = vault.spec.data.iter();
                    let items = items.map(|(name, value)| (name.clone(), fingerprint(value)));
                    self.today = items.collect();
                }
                Some((file, version))
            }
            Err(_) => None,
        };
        self.go_on(None, 0, today, Vec::from_iter(head))?;
        while let Some(step) = self.steps.pop() {
            if self.is_late() {
                self.history.gap = Some(Gap::Time);
                break;
            }
            if self.borders.contains(&step.commit.id()) {
                self.history.gap = Some(Gap::Shallow);
                continue;
            }
            let parents = step.commit.parent_ids().map(|id| self.git.find_commit(id));
            let result = parents
                .collect::<Result<Vec<_>, _>>()
                .and_then(|parents| self.go_on(Some(&step.commit), step.path, step.vault, parents));
            match result {
                Err(error) if error.code() == ErrorCode::NotFound => {
                    self.history.gap = Some(Gap::Missing);
                }
                result => result?,
            }
        }
        Ok(self.history)
    }

    /// Finds out what has changed since the parents, and goes on with them. Without a commit, this is
    /// about the files on the disk.
    fn go_on(
        &mut self,
        commit: Option<&git2::Commit<'a>>,
        path: usize,
        vault: Option<(Oid, Rc<Version>)>,
        parents: Vec<git2::Commit<'a>>,
    ) -> Result<(), git2::Error> {
        let place = commit.map(|commit| (commit.id(), path));
        let lost = place.and_then(|place| self.lost.remove(&place));
        let lost = lost.unwrap_or_default();
        let mut places = Vec::new();
        for parent in parents {
            let file = find_file(self.git, &parent, &self.history.paths[path])?;
            places.push((parent, file));
        }
        let Some((file, version)) = vault else {
            return self.go_on_without_vault(commit, path, places);
        };
        let is_new = places.iter().all(|(_, found)| found.is_none());
        let is_changed = places.iter().all(|(_, found)| *found != Some(file));
        let mut events = Vec::new();
        let mut before = Vec::new();
        let mut others = Vec::new();
        for (parent, found) in places {
            let mut place = found.map(|file| (path, file));
            if place.is_none()
                && let Some((from, file)) = self.find_moved(commit, &parent, file, &version)?
            {
                if is_new && events.is_empty() {
                    events.push(Event::Moved { from: from.clone() });
                }
                place = Some((self.number_of(from), file));
            }
            let Some((path, old_file)) = place else {
                others.push(parent);
                continue;
            };
            let old = match old_file == file {
                true => Rc::clone(&version),
                false => self.read(old_file)?,
            };
            before.push((parent, path, old_file, old));
        }
        if is_changed {
            let mut readable = Vec::new();
            for (parent, path, _, old) in &before {
                readable.push(self.last_readable(parent, *path, old)?);
            }
            if readable.is_empty() {
                let event = match self.find_deletion(others, path, Some(&version))? {
                    Some(last) => {
                        readable.push(last);
                        Event::Returned
                    }
                    None => Event::Created,
                };
                events.push(event);
            }
            self.add_entry(commit, &version, &readable, events, &lost);
        }
        let versions = before.iter().map(|(_, _, _, old)| Rc::clone(old));
        let versions: Vec<_> = versions.collect();
        for (parent, path, old_file, old) in before {
            let mut lost = lost.clone();
            if let Some(commit) = commit
                && versions.len() > 1
                && old_file != file
            {
                find_lost(commit, &version, &old, &versions, &mut lost);
            }
            self.add_step(parent, path, Some((old_file, old)), lost);
        }
        Ok(())
    }

    /// The vault is gone here. It may also be that it was gone before, and that this is only the
    /// start.
    fn go_on_without_vault(
        &mut self,
        commit: Option<&git2::Commit<'a>>,
        path: usize,
        places: Vec<(git2::Commit<'a>, Option<Oid>)>,
    ) -> Result<(), git2::Error> {
        let has_vault = places.iter().any(|(_, file)| file.is_some());
        if !has_vault {
            let parents = places.into_iter().map(|(parent, _)| parent).collect();
            self.find_deletion(parents, path, None)?;
            return Ok(());
        }
        self.history.entries.push(Entry {
            commit: commit.map(|commit| self.describe(commit)),
            changes: vec![Change {
                event: Event::Deleted,
                lost_in: None,
            }],
        });
        for (parent, file) in places {
            if let Some(file) = file {
                let version = self.read(file)?;
                self.add_step(parent, path, Some((file, version)), Lost::new());
            }
        }
        Ok(())
    }

    fn add_step(
        &mut self,
        commit: git2::Commit<'a>,
        path: usize,
        vault: Option<(Oid, Rc<Version>)>,
        lost: Lost,
    ) {
        let place = (commit.id(), path);
        if self.seen.insert(place) {
            self.lost.insert(place, lost);
            self.steps_so_far += 1;
            self.steps.push(Step {
                commit,
                number: self.steps_so_far,
                path,
                vault,
            });
        } else if let Some(known) = self.lost.get_mut(&place) {
            // Only what is lost on every way is really lost.
            known.retain(|part, _| lost.contains_key(part));
        }
    }

    fn number_of(&mut self, path: String) -> usize {
        let paths = &mut self.history.paths;
        paths
            .iter()
            .position(|known| *known == path)
            .unwrap_or_else(|| {
                paths.push(path);
                paths.len() - 1
            })
    }

    fn read(&mut self, file: Oid) -> Result<Rc<Version>, git2::Error> {
        if let Some(version) = self.versions.get(&file).and_then(Weak::upgrade) {
            return Ok(version);
        }
        let version = Rc::new(read_version(self.git, file)?);
        if version.is_missing {
            self.history.gap = Some(Gap::Missing);
        }
        self.remember_keys(&version);
        self.versions.insert(file, Rc::downgrade(&version));
        Ok(version)
    }

    fn remember_keys(&mut self, version: &Version) {
        if let Ok(vault) = &version.vault {
            let config = &vault.spec.config;
            let number = self.number_of_key(&config.public_key);
            let known = &mut self.history.keys[number].1;
            for wrapped_key in &config.wrapped_keys {
                if !known.contains(wrapped_key) {
                    known.insert(wrapped_key.clone());
                }
            }
        }
    }

    fn number_of_key(&mut self, vault_key: &str) -> usize {
        let keys = &mut self.history.keys;
        keys.iter()
            .position(|(known, _)| known == vault_key)
            .unwrap_or_else(|| {
                keys.push((vault_key.to_string(), BTreeSet::new()));
                keys.len() - 1
            })
    }

    /// If somebody has committed a broken file, the changes are those since the last good one.
    fn last_readable(
        &mut self,
        commit: &git2::Commit<'a>,
        path: usize,
        version: &Rc<Version>,
    ) -> Result<Before, git2::Error> {
        let mut before = Before {
            commit: commit.id(),
            version: Rc::clone(version),
        };
        let mut commit = commit.clone();
        let mut last_file = None;
        while before.version.vault.is_err()
            && !before.version.is_missing
            && !self.borders.contains(&commit.id())
            && commit.parent_count() > 0
            && !self.is_late()
        {
            let Ok(parent) = commit.parent(0) else {
                break;
            };
            commit = parent;
            let Ok(Some(file)) = find_file(self.git, &commit, &self.history.paths[path]) else {
                break;
            };
            if last_file != Some(file) {
                last_file = Some(file);
                before.version = self.read(file)?;
            }
            before.commit = commit.id();
        }
        Ok(before)
    }

    /// Finds the vault among the files that a commit has removed, because it has got another name
    /// or folder then. Git itself doesn't know that.
    fn find_moved(
        &mut self,
        commit: Option<&git2::Commit<'a>>,
        parent: &git2::Commit<'a>,
        file: Oid,
        version: &Version,
    ) -> Result<Option<(String, Oid)>, git2::Error> {
        let removed = match commit {
            Some(commit) => self.removed_files(parent, commit)?,
            None => self.files_not_on_disk(parent)?,
        };
        if let Some(place) = removed.iter().find(|(_, removed)| *removed == file) {
            return Ok(Some(place.clone()));
        }
        for (path, file) in removed {
            if is_vault_file_name(&path) && read_version(self.git, file)?.is_same_vault(version) {
                return Ok(Some((path, file)));
            }
        }
        Ok(None)
    }

    fn removed_files(
        &self,
        parent: &git2::Commit<'a>,
        commit: &git2::Commit<'a>,
    ) -> Result<Vec<(String, Oid)>, git2::Error> {
        let (old, new) = (parent.tree()?, commit.tree()?);
        let diff = self.git.diff_tree_to_tree(Some(&old), Some(&new), None)?;
        let removed = diff
            .deltas()
            .filter(|delta| delta.status() == Delta::Deleted);
        let removed = removed.filter_map(|delta| {
            let path = delta.old_file().path_bytes()?;
            let path = String::from_utf8(path.to_vec()).ok()?;
            Some((path, delta.old_file().id()))
        });
        Ok(removed.collect())
    }

    fn files_not_on_disk(
        &self,
        head: &git2::Commit<'a>,
    ) -> Result<Vec<(String, Oid)>, git2::Error> {
        let mut removed = Vec::new();
        head.tree()?.walk(TreeWalkMode::PreOrder, |folder, entry| {
            if let Ok(name) = entry.name()
                && entry.kind() == Some(ObjectType::Blob)
            {
                let path = format!("{folder}{name}");
                if fs::symlink_metadata(self.repository.folder.join(&path)).is_err() {
                    removed.push((path, entry.id()));
                }
            }
            TreeWalkResult::Ok
        })?;
        Ok(removed)
    }

    /// Looks for a time before these commits in which the vault was there. Somebody has deleted it
    /// then, which may have been an accident. The history goes on with that commit, and the result
    /// is what the vault was like before.
    fn find_deletion(
        &mut self,
        commits: Vec<git2::Commit<'a>>,
        path: usize,
        later: Option<&Version>,
    ) -> Result<Option<Before>, git2::Error> {
        let mut steps = BinaryHeap::new();
        let mut seen = HashSet::new();
        for commit in commits {
            seen.insert(commit.id());
            steps.push(self.step_without_vault(commit, path));
        }
        'commits: while let Some(step) = steps.pop() {
            if self.is_late() || self.borders.contains(&step.commit.id()) {
                break;
            }
            let mut last = None;
            for id in step.commit.parent_ids() {
                // This is only a search, so nothing is wrong if it ends early.
                let Ok(parent) = self.git.find_commit(id) else {
                    break 'commits;
                };
                match find_file(self.git, &parent, &self.history.paths[path])? {
                    Some(file) => last = last.or(Some((parent.id(), file))),
                    None => {
                        if seen.insert(parent.id()) {
                            steps.push(self.step_without_vault(parent, path));
                        }
                        continue 'commits;
                    }
                }
            }
            let Some((commit, file)) = last else {
                continue;
            };
            let version = self.read(file)?;
            // Another vault can have had the same name before.
            if later.is_some_and(|later| !later.is_same_vault(&version)) {
                return Ok(None);
            }
            self.add_step(step.commit, path, None, Lost::new());
            return Ok(Some(Before { commit, version }));
        }
        Ok(None)
    }

    fn step_without_vault(&mut self, commit: git2::Commit<'a>, path: usize) -> Step<'a> {
        self.steps_so_far += 1;
        Step {
            commit,
            number: self.steps_so_far,
            path,
            vault: None,
        }
    }

    fn describe(&self, commit: &git2::Commit<'a>) -> Commit {
        let real_author = |mailmap| commit.author_with_mailmap(mailmap).ok();
        let author = self.mailmap.as_ref().and_then(real_author);
        let author = author.unwrap_or_else(|| commit.author().to_owned());
        let time = author.when();
        let zone = FixedOffset::east_opt(time.offset_minutes() * 60).unwrap_or(Utc.fix());
        Commit {
            id: commit.id().to_string(),
            short_id: short_id(commit),
            author: String::from_utf8_lossy(author.name_bytes()).into_owned(),
            email: String::from_utf8_lossy(author.email_bytes()).into_owned(),
            date: zone
                .timestamp_opt(time.seconds(), 0)
                .single()
                .unwrap_or_default(),
            message: String::from_utf8_lossy(commit.message_bytes())
                .trim()
                .to_string(),
        }
    }

    fn add_entry(
        &mut self,
        commit: Option<&git2::Commit<'a>>,
        version: &Version,
        before: &[Before],
        mut events: Vec<Event>,
        lost: &Lost,
    ) {
        let readable = before.iter().filter_map(|before| {
            let vault = before.version.vault.as_ref().ok()?;
            Some((before.commit, vault))
        });
        let readable: Vec<_> = readable.collect();
        let commit = commit.map(|commit| self.describe(commit));
        match &version.vault {
            Err(reason) => events.push(Event::Unreadable(reason.clone())),
            Ok(vault) => match before.first().map(|before| &before.version.vault) {
                Some(Err(reason)) if readable.is_empty() => {
                    events.push(Event::Unknown(reason.clone()));
                }
                _ => self.compare(commit.as_ref(), vault, &readable, &mut events),
            },
        }
        if !events.is_empty() {
            let changes = events.into_iter().map(|event| Change {
                lost_in: Part::of(&event).and_then(|part| lost.get(&part).cloned()),
                event,
            });
            let changes = changes.collect();
            self.history.entries.push(Entry { commit, changes });
        }
    }

    /// Something has changed if it isn't like that in any of the versions before. After a merge
    /// there are several of them.
    fn compare(
        &mut self,
        commit: Option<&Commit>,
        vault: &Vault,
        before: &[(Oid, &Vault)],
        events: &mut Vec<Event>,
    ) {
        let config = &vault.spec.config;
        let had_vault = !before.is_empty();
        let is_nowhere = |is_same: &dyn Fn(&Vault) -> bool| {
            had_vault && !before.iter().any(|(_, old)| is_same(old))
        };
        if is_nowhere(&|old| old.spec.config.public_key == config.public_key) {
            events.push(Event::NewKey);
            if let Some(secret_key) = self.secret_key {
                for vault in before.iter().map(|(_, old)| *old).chain([vault]) {
                    // Without that, the time has to tell which values are the same.
                    let _ = self.history.unlock(vault, secret_key);
                }
            }
        }
        for setting in Setting::ALL {
            let value = setting.of(vault);
            // The first versions of SLV gave no name to a vault.
            let has_no_name = |name: &str| setting == Setting::Name && name.is_empty();
            let is_same = |old: &str| old == value || has_no_name(old) || has_no_name(&value);
            if is_nowhere(&|old| is_same(&setting.of(old))) {
                events.push(Event::Setting { setting, value });
            }
        }

        let readers = readers_of(vault);
        let old_readers: Vec<_> = before.iter().map(|(_, old)| readers_of(old)).collect();
        for (owner, reader) in &readers {
            if !old_readers.iter().any(|old| old.contains_key(owner)) {
                events.push(Event::Access {
                    reader: reader.clone(),
                    is_given: true,
                });
            }
        }
        for (owner, reader) in old_readers.first().into_iter().flatten() {
            let is_gone = !readers.contains_key(owner);
            if is_gone && old_readers.iter().all(|old| old.contains_key(owner)) {
                events.push(Event::Access {
                    reader: reader.clone(),
                    is_given: false,
                });
            }
        }

        let old_names = before.iter().flat_map(|(_, old)| old.spec.data.keys());
        let names: BTreeSet<&String> = vault.spec.data.keys().chain(old_names).collect();
        for name in names {
            if let Some(item) = self.compare_item(commit, name, vault, before) {
                let place = (self.history.entries.len(), events.len());
                if item.kind != ItemChangeKind::Removed {
                    let value = fingerprint(&vault.spec.data[name]);
                    let newer = self.seen_values.insert((name.clone(), value), place);
                    self.mark_as_old_value(newer, commit);
                }
                events.push(Event::Item(item));
            }
        }
    }

    fn compare_item(
        &mut self,
        commit: Option<&Commit>,
        name: &str,
        vault: &Vault,
        before: &[(Oid, &Vault)],
    ) -> Option<ItemChange> {
        let old_values = before.iter().filter_map(|(commit, old)| {
            let value = old.spec.data.get(name)?;
            Some((*commit, *old, value))
        });
        let old_values: Vec<_> = old_values.collect();
        let is_sealed = |value: &str| SealedSecret::is_marked(value);
        let plaintext = |value: &String| (!is_sealed(value)).then(|| value.clone());
        let Some(value) = vault.spec.data.get(name) else {
            let (commit, old, value) = old_values.first()?;
            // One of the parents has it no more, so this isn't the work of the merge.
            return (old_values.len() == before.len()).then(|| ItemChange {
                name: name.to_string(),
                kind: ItemChangeKind::Removed,
                commit: Some(commit.to_string()),
                plaintext: plaintext(value),
                is_current: false,
                same_as: None,
                key: self.number_of_key(&old.spec.config.public_key),
            });
        };
        let own_fingerprint = fingerprint(value);
        let is_current = self.today.get(name) == Some(&own_fingerprint);
        let mut encrypted_again = None;
        for (_, old, old_value) in &old_values {
            match compare_items(name, vault, old) {
                Relation::Same => return None,
                Relation::SameValue => encrypted_again = encrypted_again.or(Some(*old_value)),
                Relation::Different => {}
            }
        }
        if let Some(old_value) = encrypted_again {
            // From here on back, the same value has another text.
            let old_fingerprint = fingerprint(old_value);
            if is_current {
                self.today.insert(name.to_string(), old_fingerprint);
            }
            let newer = self
                .seen_values
                .remove(&(name.to_string(), own_fingerprint));
            if let Some(newer) = newer {
                let place = (name.to_string(), old_fingerprint);
                self.seen_values.insert(place, newer);
            }
            return None;
        }
        let kind = match old_values.first() {
            None => ItemChangeKind::Added,
            Some((_, _, old)) => match (is_sealed(old), is_sealed(value)) {
                (false, true) => ItemChangeKind::Encrypted,
                (true, false) => ItemChangeKind::Decrypted,
                _ => ItemChangeKind::Changed,
            },
        };
        Some(ItemChange {
            name: name.to_string(),
            kind,
            commit: commit.map(|commit| commit.id.clone()),
            plaintext: plaintext(value),
            is_current,
            same_as: None,
            key: self.number_of_key(&vault.spec.config.public_key),
        })
    }

    /// A newer change has brought back the value of this commit.
    fn mark_as_old_value(&mut self, newer: Option<(usize, usize)>, commit: Option<&Commit>) {
        if let Some((entry, change)) = newer
            && let Some(entry) = self.history.entries.get_mut(entry)
            && let Some(change) = entry.changes.get_mut(change)
            && let Event::Item(item) = &mut change.event
        {
            item.same_as = commit.map(|commit| commit.short_id.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commons;
    use crate::crypto::KeyType;
    use git2::{IndexAddOption, RepositoryInitOptions, Signature, Time};
    use std::cell::Cell;

    /// A repository with one vault, which a single environment can read at first.
    struct Lab {
        temp: tempfile::TempDir,
        git: Repository,
        time: Cell<i64>,
        me: SecretKey,
    }

    fn new_reader() -> (SecretKey, PublicKey) {
        let mut key = SecretKey::new(KeyType::Environment).unwrap();
        let public_key = key.public_key(false).unwrap();
        (key, public_key)
    }

    impl Lab {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let mut options = RepositoryInitOptions::new();
            let options = options.initial_head("main").unwrap();
            let git = Repository::init_opts(temp.path(), options).unwrap();
            Self {
                temp,
                git,
                time: Cell::new(1_700_000_000),
                me: new_reader().0,
            }
        }

        fn file(&self, name: &str) -> String {
            self.temp.path().join(name).to_str().unwrap().to_string()
        }

        fn create(&self, name: &str, hash: bool) -> Vault {
            let me = self.me.clone().public_key(false).unwrap();
            Vault::new(&self.file(name), "", "", hash, false, &[me]).unwrap()
        }

        fn open(&self, name: &str) -> Vault {
            let mut vault = Vault::open(&self.file(name)).unwrap();
            vault.unlock(&self.me).unwrap();
            vault
        }

        /// Commits all files as they are. The parents are the current commit and the others.
        fn commit(&self, author: &str, message: &str, others: &[&str]) -> String {
            let mut index = self.git.index().unwrap();
            index.update_all(["*"], None).unwrap();
            index.add_all(["*"], IndexAddOption::DEFAULT, None).unwrap();
            index.write().unwrap();
            let tree = self.git.find_tree(index.write_tree().unwrap()).unwrap();
            self.time.set(self.time.get() + 60);
            let time = Time::new(self.time.get(), 120);
            let email = format!("{}@example.com", author.to_lowercase());
            let signature = Signature::new(author, &email, &time).unwrap();
            let head = self.git.head().ok();
            let head = head.map(|head| head.peel_to_commit().unwrap());
            let find = |id: &&str| self.git.find_commit(Oid::from_str(id).unwrap()).unwrap();
            let parents: Vec<_> = head.into_iter().chain(others.iter().map(find)).collect();
            let parents: Vec<_> = parents.iter().collect();
            let id = self
                .git
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    message,
                    &tree,
                    &parents,
                )
                .unwrap();
            id.to_string()
        }

        /// Goes to another commit, with all files.
        fn go_to(&self, id: &str) {
            let commit = Oid::from_str(id).unwrap();
            self.git.set_head_detached(commit).unwrap();
            let mut options = git2::build::CheckoutBuilder::new();
            options.force().remove_untracked(true);
            self.git.checkout_head(Some(&mut options)).unwrap();
        }

        fn repository(&self, name: &str) -> VaultRepository {
            VaultRepository::find(&self.file(name)).unwrap().unwrap()
        }

        fn history(&self, name: &str) -> Arc<History> {
            self.repository(name).history(None, None).unwrap()
        }

        /// The history as texts, with a star at each value of today.
        fn story(&self, name: &str) -> Vec<String> {
            self.history(name).entries.iter().map(tell).collect()
        }
    }

    fn tell(entry: &Entry) -> String {
        let who = entry.commit.as_ref().map(|commit| &*commit.author);
        let changes = entry.changes.iter().map(|change| {
            let text = match &change.event {
                Event::Created => "created".to_string(),
                Event::Returned => "returned".to_string(),
                Event::Deleted => "deleted".to_string(),
                Event::Moved { from } => format!("moved from {from}"),
                Event::Unreadable(reason) => format!("unreadable: {reason}"),
                Event::Unknown(reason) => format!("unknown: {reason}"),
                Event::NewKey => "new key".to_string(),
                Event::Setting { setting, value } => format!("{setting:?}={value}"),
                Event::Access { is_given: true, .. } => "access".to_string(),
                Event::Access { .. } => "no access".to_string(),
                Event::Item(item) => {
                    let star = if item.is_current { "*" } else { "" };
                    format!("{:?} {}{star}", item.kind, item.name)
                }
            };
            match change.lost_in {
                Some(_) => format!("(lost: {text})"),
                None => text,
            }
        });
        let changes: Vec<_> = changes.collect();
        format!("{}: {}", who.unwrap_or("?"), changes.join(", "))
    }

    /// The same encrypted text, but with another time.
    fn encrypted_later(vault: &mut Vault, name: &str, seconds: u32) {
        let value = vault.spec.data.get_mut(name).unwrap();
        let (start, encoded) = value.rsplit_once('_').unwrap();
        let mut bytes = commons::decode(encoded).unwrap();
        let time = u32::from_be_bytes(bytes[2..6].try_into().unwrap()) + seconds;
        bytes[2..6].copy_from_slice(&time.to_be_bytes());
        *value = format!("{start}_{}", commons::encode(&bytes));
        vault.update("", "", "", None).unwrap();
    }

    #[test]
    fn a_history_tells_who_has_changed_what() {
        let lab = Lab::new();
        let mut vault = lab.create("ci.slv.yaml", false);
        vault.put("A", b"1", true).unwrap();
        vault.put("B", b"1", true).unwrap();
        let first = lab.commit("Alice", "Add the vault\n\nIt has two items.\n", &[]);
        fs::write(lab.file("other.txt"), "x").unwrap();
        lab.commit("Eve", "This has nothing to do with it", &[]);
        vault.put("A", b"2", true).unwrap();
        vault.put("PLAIN", b"x", false).unwrap();
        let second = lab.commit("Bob", "Rotate A", &[]);
        vault.delete_item("B").unwrap();
        vault.put("PLAIN", b"x", true).unwrap();
        vault.share(&new_reader().1).unwrap();
        vault.update("web", "shop", "Opaque", None).unwrap();
        lab.commit("Carol", "Clean up", &[]);
        vault.put("C", b"1", true).unwrap();
        vault.put("A", b"3", false).unwrap();

        assert_eq!(
            lab.story("ci.slv.yaml"),
            [
                "?: Decrypted A*, Added C*",
                "Carol: Name=web, Namespace=shop, Type=Opaque, access, Removed B, Encrypted PLAIN*",
                "Bob: Changed A, Added PLAIN",
                "Alice: created, access, Added A, Added B",
            ]
        );
        let history = lab.history("ci.slv.yaml");
        assert_eq!(history.gap, None);
        let last_changes = history.last_changes();
        let who = |name| Some(&*last_changes.get(name)?.commit.as_ref()?.author);
        assert!(last_changes["A"].commit.is_none() && last_changes["C"].commit.is_none());
        assert_eq!(who("PLAIN"), Some("Carol"));
        assert!(!last_changes.contains_key("B"));
        // What was removed is still in the commit before.
        let removed = history.entries[1].item("B").unwrap();
        assert_eq!(removed.commit.as_ref(), Some(&second));
        let commit = history.entries[3].commit.as_ref().unwrap();
        assert_eq!(commit.id, first);
        assert!(first.starts_with(&commit.short_id) && commit.short_id.len() < 12);
        assert_eq!(commit.title(), "Add the vault");
        assert!(commit.message.ends_with("It has two items."));
        assert_eq!(commit.email, "alice@example.com");
        assert_eq!(commit.date.to_rfc3339(), "2023-11-15T00:14:20+02:00");
        let readers = history.readers().into_iter();
        let names = Names(
            readers
                .map(|key| (key, Some("reader".to_string())))
                .collect(),
        );
        let summary = |entry: usize| history.entries[entry].summary(&names);
        assert_eq!(summary(0), ["Added: C", "Plain text now: A"]);
        assert_eq!(
            summary(1),
            [
                "Name: web",
                "Namespace: shop",
                "Type: Opaque",
                "Access for: reader",
                "Removed: B",
                "Encrypted: PLAIN",
            ]
        );
        assert_eq!(summary(3), ["Created", "Access for: reader", "Added: A, B"]);
        assert_eq!(history.readers().len(), 2);
    }

    #[test]
    fn a_change_without_meaning_is_no_entry() {
        let lab = Lab::new();
        let mut vault = lab.create("v.slv.yaml", true);
        vault.put("A", b"1", true).unwrap();
        lab.commit("Alice", "1", &[]);
        let text = fs::read_to_string(lab.file("v.slv.yaml")).unwrap();
        let version = format!("slv.sh/version: {}", crate::config::VERSION);
        assert!(text.contains(&version));
        fs::write(
            lab.file("v.slv.yaml"),
            text.replace(&version, "slv.sh/version: 0.1")
                .replace('\n', "\r\n"),
        )
        .unwrap();
        lab.commit("Bob", "Only another version of SLV", &[]);
        // The fingerprint tells that this is the same value.
        lab.open("v.slv.yaml").put("A", b"1", true).unwrap();
        lab.commit("Carol", "The same once more", &[]);
        assert_eq!(
            lab.story("v.slv.yaml"),
            ["Alice: created, access, Added A*"]
        );
    }

    #[test]
    fn a_merge_belongs_to_those_who_did_the_work() {
        let lab = Lab::new();
        let file = "v.slv.yaml";
        let mut vault = lab.create(file, false);
        for name in ["A", "B", "C"] {
            vault.put(name, b"1", true).unwrap();
        }
        let base = lab.commit("Alice", "base", &[]);
        vault.put("A", b"2", true).unwrap();
        vault.put("C", b"2", true).unwrap();
        let ours = lab.commit("Bob", "ours", &[]);
        lab.go_to(&base);
        let mut vault = lab.open(file);
        vault.put("B", b"3", true).unwrap();
        vault.put("C", b"3", true).unwrap();
        let theirs = lab.commit("Carol", "theirs", &[]);
        lab.go_to(&ours);
        let theirs_vault = lab.repository(file).vault_at(&theirs).unwrap();
        lab.open(file)
            .restore(&["B".to_string()], &theirs_vault)
            .unwrap();
        lab.commit("Dave", "merge", &[&theirs]);
        // For C, the merge has taken the value that is older, so Carol didn't change it last.
        assert_eq!(
            lab.story(file),
            [
                "Carol: Changed B*, (lost: Changed C)",
                "Bob: Changed A*, Changed C*",
                "Alice: created, access, Added A, Added B, Added C",
            ]
        );
        let history = lab.history(file);
        let author = |name| &history.last_changes()[name].commit.as_ref().unwrap().author;
        assert_eq!(
            [author("A"), author("B"), author("C")],
            ["Bob", "Carol", "Bob"]
        );

        // Whoever decides for something else has changed it.
        lab.go_to(&ours);
        let mut vault = lab.open(file);
        vault.restore(&["B".to_string()], &theirs_vault).unwrap();
        vault.put("C", b"4", true).unwrap();
        lab.commit("Dave", "merge", &[&theirs]);
        let story = lab.story(file);
        assert_eq!(story[0], "Dave: Changed C*");
        assert_eq!(story[1], "Carol: Changed B*, Changed C");
    }

    #[test]
    fn what_a_merge_drops_stays_visible() {
        let lab = Lab::new();
        let file = "v.slv.yaml";
        let (_, eve) = new_reader();
        let mut vault = lab.create(file, false);
        vault.share(&eve).unwrap();
        for name in ["A", "B", "C"] {
            vault.put(name, b"1", true).unwrap();
        }
        vault.put("PLAIN", b"1", false).unwrap();
        let base = lab.commit("Alice", "base", &[]);
        vault.put("A", b"2", true).unwrap();
        vault.put("NEW", b"1", true).unwrap();
        vault.put("PLAIN", b"2", false).unwrap();
        vault.delete_item("B").unwrap();
        lab.commit("Bob", "New values", &[]);
        vault.revoke(&[eve], false).unwrap();
        let ours = lab.commit("Bob", "Eve has left", &[]);
        lab.go_to(&base);
        lab.open(file).put("C", b"2", true).unwrap();
        let theirs = lab.commit("Carol", "theirs", &[]);
        // Somebody has a conflict, and takes the other file as a whole.
        lab.go_to(&ours);
        let their_file = format!("{theirs}:{file}");
        let their_file = lab.git.revparse_single(&their_file).unwrap();
        fs::write(lab.file(file), their_file.as_blob().unwrap().content()).unwrap();
        let merge = lab.commit("Dave", "merge", &[&theirs]);
        fs::write(lab.file("other.txt"), "x").unwrap();
        lab.commit("Dave", "Something else", &[]);
        assert_eq!(
            lab.story(file),
            [
                "Carol: Changed C*",
                "Bob: (lost: new key), (lost: no access)",
                "Bob: (lost: Changed A), (lost: Removed B), (lost: Added NEW), (lost: Changed PLAIN)",
                "Alice: created, access, access, Added A*, Added B*, Added C, Added PLAIN*",
            ]
        );
        let history = lab.history(file);
        let lost_in = history.entries[1].changes[0].lost_in.as_deref().unwrap();
        assert!(merge.starts_with(lost_in));
        let summary = history.entries[1].summary(&Names::unknown());
        assert_eq!(
            summary[0],
            format!("Lost in the merge {lost_in}: New key for the vault")
        );
        assert!(history.last_changes()["A"].item("NEW").is_none());

        // Once somebody has repaired it, the new value is what counts.
        lab.open(file).put("A", b"2", true).unwrap();
        lab.commit("Bob", "Once more", &[]);
        assert_eq!(lab.story(file)[0], "Bob: Changed A*");
    }

    #[test]
    fn a_vault_keeps_its_history_when_it_moves() {
        let lab = Lab::new();
        let mut vault = lab.create("a.slv.yaml", false);
        vault.put("A", b"1", true).unwrap();
        lab.create("other.slv.yaml", false);
        fs::rename(lab.file("a.slv.yaml"), lab.file("a.yaml")).unwrap();
        let first = lab.commit("Alice", "1", &[]);
        fs::rename(lab.file("a.yaml"), lab.file("a.slv.yaml")).unwrap();
        lab.commit("Alice", "Now it ends like a vault", &[]);
        fs::create_dir_all(lab.temp.path().join("deep/er")).unwrap();
        fs::rename(lab.file("a.slv.yaml"), lab.file("deep/er/b.slv.yaml")).unwrap();
        fs::remove_file(lab.file("other.slv.yaml")).unwrap();
        lab.commit("Bob", "Only another name", &[]);
        // This one gets another key as well.
        let (_, eve) = new_reader();
        let mut vault = lab.open("deep/er/b.slv.yaml");
        vault.share(&eve).unwrap();
        lab.commit("Carol", "Eve", &[]);
        vault.revoke(&[eve], false).unwrap();
        fs::rename(lab.file("deep/er/b.slv.yaml"), lab.file("c.slv.yaml")).unwrap();
        lab.commit("Dave", "No Eve", &[]);
        let past = [
            "Dave: moved from deep/er/b.slv.yaml, new key, no access",
            "Carol: access",
            "Bob: moved from a.slv.yaml",
            "Alice: moved from a.yaml",
            "Alice: created, access, Added A*",
        ];
        assert_eq!(lab.story("c.slv.yaml"), past);
        let old = lab.repository("c.slv.yaml").vault_at(&first).unwrap();
        assert_eq!(old.get_item_names(), ["A"]);
        assert_eq!(old.path(), lab.file("c.slv.yaml"));

        fs::rename(lab.file("c.slv.yaml"), lab.file("d.slv.yaml")).unwrap();
        let story = lab.story("d.slv.yaml");
        assert_eq!(story[0], "?: moved from c.slv.yaml");
        assert_eq!(story[1..], past);
        // A copy has a life of its own.
        fs::copy(lab.file("d.slv.yaml"), lab.file("c.slv.yaml")).unwrap();
        assert_eq!(lab.story("d.slv.yaml"), ["?: created, access, Added A*"]);
    }

    #[test]
    fn a_vault_that_was_deleted_keeps_its_history() {
        let lab = Lab::new();
        let file = "v.slv.yaml";
        let mut vault = lab.create(file, false);
        vault.put("A", b"1", true).unwrap();
        vault.put("B", b"1", true).unwrap();
        lab.commit("Alice", "1", &[]);
        let content = fs::read(lab.file(file)).unwrap();
        fs::remove_file(lab.file(file)).unwrap();
        assert_eq!(lab.story(file)[0], "?: deleted");
        lab.commit("Bob", "Oh no", &[]);
        fs::write(lab.file("x.txt"), "x").unwrap();
        lab.commit("Eve", "Something else", &[]);
        let past = ["Bob: deleted", "Alice: created, access, Added A, Added B"];
        assert_eq!(lab.story(file), past);
        assert!(lab.repository(file).vault_at("HEAD").is_err());

        fs::write(lab.file(file), &content).unwrap();
        lab.open(file).put("A", b"2", true).unwrap();
        lab.commit("Carol", "It's back", &[]);
        assert_eq!(
            lab.story(file),
            [
                "Carol: returned, Changed A*",
                "Bob: deleted",
                "Alice: created, access, Added A, Added B*",
            ]
        );
        // Another vault with the same name has nothing to do with it.
        fs::remove_file(lab.file(file)).unwrap();
        lab.commit("Bob", "Away with it", &[]);
        let mut vault = lab.create(file, false);
        let time = Value::from("2001-01-01T00:00:00Z");
        vault.metadata.insert("creationTimestamp".to_string(), time);
        vault.put("A", b"1", true).unwrap();
        lab.commit("Dave", "A new one", &[]);
        assert_eq!(lab.story(file), ["Dave: created, access, Added A*"]);
        let never = VaultRepository::find(&lab.file("never.slv.yaml")).unwrap();
        assert_eq!(
            never.unwrap().history(None, None).err(),
            Some(VaultError::NotFound)
        );
    }

    #[test]
    fn a_new_key_changes_no_value() {
        for hash in [false, true] {
            let lab = Lab::new();
            let file = "v.slv.yaml";
            let (_, eve) = new_reader();
            let mut vault = lab.create(file, hash);
            vault.share(&eve).unwrap();
            for name in ["A", "B", "C", "D"] {
                vault.put(name, b"1", true).unwrap();
            }
            vault.put("PLAIN", b"1", false).unwrap();
            lab.commit("Alice", "1", &[]);
            vault.revoke(&[eve], false).unwrap();
            vault.put("B", b"2", true).unwrap();
            encrypted_later(&mut vault, "B", 60);
            vault.delete_item("C").unwrap();
            vault.put("E", b"1", true).unwrap();
            lab.commit("Bob", "2", &[]);
            assert_eq!(
                lab.story(file),
                [
                    "Bob: new key, no access, Changed B*, Removed C, Added E*",
                    "Alice: created, access, access, Added A*, Added B, Added C, Added D*, Added PLAIN*",
                ]
            );
        }
    }

    #[test]
    fn a_value_is_known_again_behind_a_new_key() {
        let lab = Lab::new();
        let file = "v.slv.yaml";
        let (_, eve) = new_reader();
        let mut vault = lab.create(file, false);
        vault.share(&eve).unwrap();
        vault.put("A", b"1", true).unwrap();
        let first = lab.commit("Alice", "1", &[]);
        vault.revoke(&[eve], false).unwrap();
        lab.commit("Bob", "2", &[]);
        vault.delete_item("A").unwrap();
        lab.commit("Carol", "3", &[]);
        let old = lab.repository(file).vault_at("HEAD~1").unwrap();
        vault.restore(&["A".to_string()], &old).unwrap();
        assert_eq!(
            lab.story(file),
            [
                "?: Added A*",
                "Carol: Removed A",
                "Bob: new key, no access",
                "Alice: created, access, access, Added A*",
            ]
        );
        let history = lab.history(file);
        let restored = history.entries[0].item("A").unwrap();
        assert!(first.starts_with(restored.same_as.as_deref().unwrap()));
    }

    #[test]
    fn a_key_shows_what_a_new_key_hides() {
        let lab = Lab::new();
        let file = "v.slv.yaml";
        let (_, eve) = new_reader();
        let (stranger, _) = new_reader();
        let mut vault = lab.create(file, false);
        for name in ["A", "B"] {
            vault.put(name, b"1", true).unwrap();
        }
        lab.commit("Alice", "1", &[]);
        // Both keys of the vault are only known from later versions.
        vault.share(&eve).unwrap();
        vault.put("A", b"2", true).unwrap();
        vault.put("B", b"1", true).unwrap();
        vault.revoke(&[eve], false).unwrap();
        lab.commit("Bob", "2", &[]);
        let story = |key: Option<&SecretKey>| -> Vec<String> {
            let history = lab.repository(file).history(None, key).unwrap();
            history.entries.iter().map(tell).collect()
        };
        for key in [None, Some(&stranger)] {
            let expected = ["Bob: new key", "Alice: created, access, Added A*, Added B*"];
            assert_eq!(story(key), expected);
        }
        let expected = [
            "Bob: new key, Changed A*",
            "Alice: created, access, Added A, Added B*",
        ];
        assert_eq!(story(Some(&lab.me)), expected);
    }

    #[test]
    fn the_history_says_where_it_ends() {
        let lab = Lab::new();
        let file = "v.slv.yaml";
        let mut vault = lab.create(file, false);
        let mut ids = Vec::new();
        for number in ["1", "2", "3"] {
            vault.put("A", number.as_bytes(), true).unwrap();
            ids.push(lab.commit("Alice", number, &[]));
        }
        let shallow = lab.git.path().join("shallow");
        fs::write(&shallow, format!("{}\n", ids[1])).unwrap();
        let history = lab.history(file);
        assert_eq!(history.gap, Some(Gap::Shallow));
        assert_eq!(lab.story(file), ["Alice: Changed A*"]);
        fs::write(&shallow, format!("{}\n", ids[0])).unwrap();
        assert_eq!(lab.history(file).gap, Some(Gap::Shallow));
        fs::remove_file(&shallow).unwrap();

        let repository = lab.repository(file);
        let history = repository
            .history(Some(std::time::Duration::ZERO), None)
            .unwrap();
        assert_eq!((history.gap, history.entries.len()), (Some(Gap::Time), 0));
        assert_eq!(lab.history(file).entries.len(), 3);
        // Reading it takes time, so it happens only once.
        assert!(repository.history(None, None).unwrap().entries.is_empty());

        // A partial clone has no old versions of the files.
        let object = |id: &str| lab.git.path().join("objects").join(&id[..2]).join(&id[2..]);
        let commit = lab
            .git
            .find_commit(Oid::from_str(&ids[1]).unwrap())
            .unwrap();
        let old_file = find_file(&lab.git, &commit, file).unwrap().unwrap();
        fs::remove_file(object(&old_file.to_string())).unwrap();
        assert_eq!(lab.history(file).gap, Some(Gap::Missing));
        let missing = "the content isn't on this computer";
        assert_eq!(
            lab.story(file),
            [
                format!("Alice: unknown: {missing}"),
                format!("Alice: unreadable: {missing}"),
                "Alice: created, access, Added A".to_string(),
            ]
        );
        assert!(lab.history(file).last_changes().is_empty());
        fs::remove_file(object(&ids[0])).unwrap();
        let history = lab.history(file);
        assert_eq!(
            (history.gap, history.entries.len()),
            (Some(Gap::Missing), 1)
        );
    }

    #[test]
    fn a_broken_version_hides_nothing() {
        let lab = Lab::new();
        let file = "v.slv.yaml";
        let mut vault = lab.create(file, false);
        vault.put("A", b"1", true).unwrap();
        lab.commit("Alice", "1", &[]);
        let good = fs::read_to_string(lab.file(file)).unwrap();
        let conflict = format!("{good}<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> other\n");
        for broken in [&conflict, "- x\n", "just a text", "", "a: ["] {
            fs::write(lab.file(file), broken).unwrap();
            lab.commit("Bob", "Oops", &[]);
        }
        let story = lab.story(file);
        assert_eq!(story.len(), 6);
        assert_eq!(
            story[4],
            "Bob: unreadable: a merge conflict isn't solved in it"
        );
        assert!(lab.repository(file).vault_at("HEAD").is_err());
        fs::write(lab.file(file), &good).unwrap();
        lab.open(file).put("B", b"1", true).unwrap();
        lab.commit("Carol", "Repaired", &[]);
        let story = lab.story(file);
        assert_eq!(story[0], "Carol: Added B*");
        assert_eq!(story[6], "Alice: created, access, Added A*");
    }

    #[test]
    fn files_of_the_first_versions_are_understood() {
        let lab = Lab::new();
        let file = "v.slv.yaml";
        let mut vault = lab.create(file, false);
        vault.put("A", b"1", true).unwrap();
        let new = fs::read(lab.file(file)).unwrap();
        let new = commons::parse_yaml_value(&new).unwrap();
        let spec = &new["spec"];
        let (data, config) = (&spec["slvData"], &spec["slvConfig"]);
        let fields = serde_json::json!({"slvSecrets": data, "slvConfig": config});
        let layouts = [
            fields.clone(),
            serde_json::json!({"vault": fields}),
            serde_json::json!({"spec": fields}),
            serde_json::json!({"slvData": data, "slvConfig": config}),
            new.clone(),
        ];
        for layout in &layouts {
            commons::write_to_yaml(lab.file(file), layout).unwrap();
            let id = lab.commit("Alice", "another layout", &[]);
            let old = lab.repository(file).vault_at(&id).unwrap();
            assert_eq!(old.get_item_names(), ["A"]);
        }
        assert_eq!(lab.story(file), ["Alice: created, access, Added A*"]);
    }

    #[test]
    fn old_values_open_for_everybody_who_had_the_key() {
        let lab = Lab::new();
        let file = "v.slv.yaml";
        let (bob_key, bob) = new_reader();
        let (eve_key, eve) = new_reader();
        let (stranger, stranger_key) = new_reader();
        let mut vault = lab.create(file, false);
        vault.put("A", b"old", true).unwrap();
        vault.put("GONE", b"gone", true).unwrap();
        vault.put("PLAIN", b"plain", false).unwrap();
        let first = lab.commit("Alice", "1", &[]);
        let tree = lab.git.revparse_single(&first).unwrap();
        lab.git.tag_lightweight("v1.0", &tree, false).unwrap();
        // Bob and Eve get access after that, but the vault still has the same key.
        vault.share(&bob).unwrap();
        vault.share(&eve).unwrap();
        vault.put("A", b"new", true).unwrap();
        vault.delete_item("GONE").unwrap();
        vault.put("PLAIN", b"other", false).unwrap();
        lab.commit("Alice", "2", &[]);
        let repository = lab.repository(file);
        for key in [&lab.me, &bob_key, &eve_key] {
            for revision in ["v1.0", "HEAD~1", &first[..10]] {
                let old = repository.vault_at(revision).unwrap();
                assert!(old.is_locked());
                repository.unlock(&old, key).unwrap();
                assert_eq!(old.get_value("A").unwrap(), b"old");
            }
        }
        let old = repository.vault_at("v1.0").unwrap();
        let error = repository.unlock(&old, &stranger).unwrap_err();
        assert_eq!(error, VaultError::NotAccessible);
        for (revision, problem) in [
            ("nothing", "there is no commit nothing in this repository"),
            (
                "HEAD:v.slv.yaml",
                "there is no commit HEAD:v.slv.yaml in this repository",
            ),
        ] {
            let error = repository.vault_at(revision).err().unwrap();
            assert_eq!(error.to_string(), problem);
        }

        // As long as the key is the same, nobody needs it to bring something back.
        let mut today = Vault::open(&lab.file(file)).unwrap();
        let readers = today.spec.config.wrapped_keys.clone();
        let names = ["A", "GONE", "PLAIN"].map(str::to_string);
        assert!(names.iter().all(|name| today.fits(&old.get(name).unwrap())));
        today.restore(&names, &old).unwrap();
        assert_eq!(
            today.restore(&["X".to_string()], &old),
            Err(VaultError::ItemNotFound)
        );
        assert!(today.is_locked() && old.is_locked());
        assert_eq!(today.spec.config.wrapped_keys, readers);
        assert_eq!(
            lab.story(file)[0],
            "?: Changed A*, Added GONE*, Changed PLAIN*"
        );
        let history = lab.history(file);
        let restored = history.entries[0].item("A").unwrap();
        assert!(first.starts_with(restored.same_as.as_deref().unwrap()));
        assert_eq!(history.entries[1].item("A").unwrap().same_as, None);
        assert!(history.former_readers(&old, &today).is_empty());
        lab.commit("Alice", "3", &[]);

        // Without Eve there is another key.
        let mut vault = lab.open(file);
        vault.revoke(std::slice::from_ref(&eve), false).unwrap();
        lab.commit("Alice", "4", &[]);
        let mut today = Vault::open(&lab.file(file)).unwrap();
        let old = repository.vault_at("HEAD~2").unwrap();
        assert!(!today.fits(&old.get("A").unwrap()) && today.fits(&old.get("PLAIN").unwrap()));
        assert_eq!(
            today.restore(&["A".to_string()], &old),
            Err(VaultError::Locked)
        );
        repository.unlock(&old, &bob_key).unwrap();
        today.restore(&["A".to_string()], &old).unwrap();
        assert!(today.is_locked());
        let readable = lab.open(file);
        assert_eq!(readable.get_value("A").unwrap(), b"new");
        today.unlock(&bob_key).unwrap();
        assert!(
            Vault::open(&lab.file(file))
                .unwrap()
                .unlock(&eve_key)
                .is_err()
        );
        // The old versions are still open to Eve, and so is this value.
        repository
            .unlock(&repository.vault_at("v1.0").unwrap(), &eve_key)
            .unwrap();
        let history = lab.history(file);
        let former = history.former_readers(&old, &today);
        assert_eq!(former.len(), 1);
        assert!(former[0].has_same_owner(&eve));
        let can_read = |entry: usize, name: &str, reader| {
            let item = history.entries[entry].item(name).unwrap();
            history.is_readable_by(item, reader)
        };
        assert!(can_read(0, "A", &bob) && !can_read(0, "A", &eve));
        let first = history.entries.len() - 1;
        assert!(can_read(first, "A", &eve) && !can_read(first, "A", &stranger_key));
        assert!(can_read(first, "PLAIN", &stranger_key));
    }

    #[test]
    fn not_every_vault_has_a_history() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("v.slv.yaml");
        let path = path.to_str().unwrap();
        Vault::new(path, "", "", false, false, &[new_reader().1]).unwrap();
        assert!(VaultRepository::find(path).unwrap().is_none());
        let url = "https://example.com/v.slv.yaml";
        assert!(VaultRepository::find(url).unwrap().is_none());

        // A new repository has no commit yet, and later nobody has to commit the vault.
        let lab = Lab::new();
        lab.create("v.slv.yaml", false)
            .put("A", b"1", true)
            .unwrap();
        let new = ["?: created, access, Added A*"];
        assert_eq!(lab.story("v.slv.yaml"), new);
        fs::write(lab.file(".gitignore"), "*.slv.yaml\n").unwrap();
        lab.commit("Alice", "Not the vault", &[]);
        assert_eq!(lab.story("v.slv.yaml"), new);
        assert_eq!(lab.history("v.slv.yaml").gap, None);
    }

    #[test]
    fn names_are_those_that_git_shows() {
        let lab = Lab::new();
        lab.create("Shop.slv.yaml", false);
        fs::write(
            lab.file(".mailmap"),
            "Alice Example <alice@example.org> <alice@example.com>\n",
        )
        .unwrap();
        lab.commit("Alice", "1", &[]);
        let history = lab.history("Shop.slv.yaml");
        let commit = history.entries[0].commit.as_ref().unwrap();
        assert_eq!(commit.author, "Alice Example");
        assert_eq!(commit.email, "alice@example.org");

        // On many disks, this is still the same file.
        let mut config = lab.git.config().unwrap();
        config.set_bool("core.ignorecase", true).unwrap();
        fs::rename(lab.file("Shop.slv.yaml"), lab.file("shop.slv.yaml")).unwrap();
        assert_eq!(
            lab.story("shop.slv.yaml"),
            ["Alice Example: created, access"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_leads_to_the_history_of_the_real_file() {
        let lab = Lab::new();
        lab.create("v.slv.yaml", false);
        lab.commit("Alice", "1", &[]);
        let elsewhere = tempfile::tempdir().unwrap();
        let link = elsewhere.path().join("link.slv.yaml");
        std::os::unix::fs::symlink(lab.file("v.slv.yaml"), &link).unwrap();
        let repository = VaultRepository::find(link.to_str().unwrap());
        let history = repository.unwrap().unwrap().history(None, None).unwrap();
        assert_eq!(tell(&history.entries[0]), "Alice: created, access");
    }
}
