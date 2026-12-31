//! Vaults and the secrets in them. Every action reads the file again, so the page never writes back
//! something old.

use super::environments::{People, key_of, keys_of};
use super::{Failure, Outcome, files, history, place, watch, with_slashes};
use crate::browser;
use crate::shared::Shared;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use slv_core::crypto::PublicKey;
use slv_core::export::{self, Entry, Format};
use slv_core::helpers;
use slv_core::vaults::{Vault, VaultError, is_vault_file_name};
use slv_tui::support::clipboard;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Enough of an encrypted value to look at. They all begin in the same way, but no two end alike.
const SEALED_START: usize = 12;
const SEALED_END: usize = 72;
/// Stands for every secret, whatever its length.
const CONCEALED: &str = "••••••••";

#[derive(Deserialize)]
pub struct Target {
    pub path: String,
    /// The state of the file that the page knows. If the file has another one, nothing is written.
    version: Option<String>,
}

pub struct Opened {
    pub vault: Vault,
    pub version: String,
}

fn vault_place(shared: &Shared, path: &str) -> Result<PathBuf, Failure> {
    let place = place(shared, path)?;
    let name = place.file_name().unwrap_or_default().to_string_lossy();
    match is_vault_file_name(&name) {
        true => Ok(place),
        false => Err(format!("{name} has no name of a vault.").into()),
    }
}

fn text_of(place: &Path) -> Result<&str, Failure> {
    place
        .to_str()
        .ok_or_else(|| "SLV can't use this path, because it isn't UTF-8.".into())
}

/// The complete path of a vault.
pub fn file_of(shared: &Shared, path: &str) -> Result<String, Failure> {
    Ok(text_of(&vault_place(shared, path)?)?.to_string())
}

/// Reads a vault, and opens it if the environment of the user can do that.
pub fn read(shared: &Shared, path: &str) -> Result<Opened, Failure> {
    let place = vault_place(shared, path)?;
    let mut vault = Vault::open(text_of(&place)?)?;
    let digest = Sha256::digest(fs::read(&place)?);
    let version = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if let Some(key) = shared.access().key {
        let _ = vault.unlock(&key);
    }
    Ok(Opened { vault, version })
}

/// The same, for a change.
pub fn read_to_change(shared: &Shared, target: &Target) -> Result<Opened, Failure> {
    let opened = read(shared, &target.path)?;
    match &target.version {
        Some(version) if *version != opened.version => Err(Failure::changed()),
        _ => Ok(opened),
    }
}

fn folder_and_file(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

pub fn list(shared: &Shared) -> Outcome {
    let begin = Instant::now();
    let found = helpers::nearby_vault_files(&shared.folder, watch::PATIENCE);
    let is_complete = begin.elapsed() < watch::PATIENCE;
    let key = shared.access().key;
    let vaults: Vec<Value> = found
        .iter()
        .map(|file| {
            let path = with_slashes(Path::new(file));
            let (folder, name) = folder_and_file(&path);
            let place = shared.folder.join(file);
            let changed = fs::metadata(&place).and_then(|data| data.modified()).ok();
            let mut summary = json!({
                "path": path,
                "folder": folder,
                "file": name,
                "changed": changed.map(milliseconds),
            });
            let more = match place
                .to_str()
                .ok_or(VaultError::NotFound)
                .and_then(Vault::open)
            {
                Ok(vault) => json!({
                    "name": vault.name(),
                    "namespace": vault.namespace(),
                    "secrets": vault.get_item_names(),
                    "readers": vault.list_accessors().map_or(0, |readers| readers.len()),
                    "isOpen": key.as_ref().is_some_and(|key| vault.is_accessible_by(key)),
                }),
                Err(error) => json!({ "error": error.to_string() }),
            };
            merge(&mut summary, more);
            summary
        })
        .collect();
    let is_home = Some(&shared.folder) == std::env::home_dir().as_ref();
    let only_here = is_home || shared.folder.parent().is_none();
    Ok(json!({ "vaults": vaults, "isComplete": is_complete, "onlyHere": only_here }))
}

fn shorten(sealed: &str) -> String {
    let length = sealed.chars().count();
    if length <= SEALED_START + SEALED_END {
        return sealed.to_string();
    }
    let start = sealed.chars().take(SEALED_START);
    start
        .chain(['…'])
        .chain(sealed.chars().skip(length - SEALED_END))
        .collect()
}

fn milliseconds(time: SystemTime) -> u64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    since.as_millis() as u64
}

fn merge(value: &mut Value, more: Value) {
    if let (Value::Object(value), Value::Object(more)) = (value, more) {
        value.extend(more);
    }
}

/// Everything about a vault that anybody can see in its file, and whether the user can open it.
fn view(shared: &Shared, path: &str) -> Outcome {
    let Opened { vault, version } = read(shared, path)?;
    let people = People::known(shared);
    let mut items = Vec::new();
    for (name, item) in vault.get_all_items()? {
        let raw = item.raw_value();
        let at = item.encrypted_at().map(|time| time.timestamp_millis());
        items.push(match item.is_plaintext() {
            true => json!({ "name": name, "isPlain": true, "value": raw }),
            false => json!({
                "name": name,
                "isPlain": false,
                "sealed": shorten(raw),
                "at": at,
                "fingerprint": item.hash(),
                "isDamaged": at.is_none(),
            }),
        });
    }
    let mut readers = Vec::new();
    for reader in vault.list_accessors()? {
        readers.push(people.describe(&reader)?);
    }
    let (folder, file) = folder_and_file(path);
    let key = PublicKey::from_string(&vault.spec.config.public_key)?;
    Ok(json!({
        "path": path,
        "folder": folder,
        "file": file,
        "version": version,
        "name": vault.name(),
        "namespace": vault.namespace(),
        "type": vault.vault_type,
        "publicKey": vault.spec.config.public_key,
        "isQuantumSafe": key.is_quantum_safe(),
        "hasFingerprints": vault.spec.config.hash,
        "isOpen": !vault.is_locked(),
        "items": items,
        "readers": readers,
    }))
}

pub fn open(shared: &Shared, target: Target) -> Outcome {
    view(shared, &target.path)
}

#[derive(Deserialize)]
pub struct New {
    path: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    namespace: String,
    #[serde(default, rename = "hasFingerprints")]
    has_fingerprints: bool,
    #[serde(default, rename = "isClassic")]
    is_classic: bool,
    readers: Vec<String>,
}

pub fn create(shared: &Shared, new: New) -> Outcome {
    let (_, file) = folder_and_file(&new.path);
    let path = match is_vault_file_name(file) {
        true => new.path.clone(),
        false => format!("{}.slv.yaml", new.path),
    };
    if matches!(folder_and_file(&path).1, ".slv.yaml" | ".slv.yml" | ".slv") {
        return Err("A vault needs a name.".into());
    }
    let place = vault_place(shared, &path)?;
    let readers = keys_of(&new.readers)?;
    if readers.is_empty() {
        return Err("Nobody could read this vault. Choose at least one reader.".into());
    }
    check_new_readers(shared, &[], &readers)?;
    let _files = shared.files();
    Vault::new(
        text_of(&place)?,
        new.name.trim(),
        new.namespace.trim(),
        new.has_fingerprints,
        !new.is_classic,
        &readers,
    )?;
    shared.log("created", "", &path);
    view(shared, &path)
}

#[derive(Deserialize)]
pub struct Details {
    #[serde(flatten)]
    target: Target,
    name: String,
    namespace: String,
    #[serde(rename = "type")]
    secret_type: String,
}

pub fn update(shared: &Shared, new: Details) -> Outcome {
    let _files = shared.files();
    let mut vault = read_to_change(shared, &new.target)?.vault;
    let (name, namespace, kind) = (
        new.name.trim(),
        new.namespace.trim(),
        new.secret_type.trim(),
    );
    // For the vault, empty means that something stays as it is. Here, somebody has emptied a field.
    if namespace.is_empty() {
        vault.metadata.remove("namespace");
    }
    if kind.is_empty() {
        vault.vault_type.clear();
    }
    vault.update(name, namespace, kind, None)?;
    shared.log("changed", "details", &new.target.path);
    view(shared, &new.target.path)
}

#[derive(Deserialize)]
pub struct NewName {
    path: String,
    file: String,
}

pub fn rename(shared: &Shared, new: NewName) -> Outcome {
    let _files = shared.files();
    let file = new.file.trim();
    if file.contains(['/', '\\']) {
        return Err("The name of a file can't contain / or \\.".into());
    }
    if !file.ends_with(".slv.yaml") && !file.ends_with(".slv.yml") {
        return Err("The name has to end with .slv.yaml or .slv.yml.".into());
    }
    let (folder, _) = folder_and_file(&new.path);
    let path = match folder {
        "" => file.to_string(),
        folder => format!("{folder}/{file}"),
    };
    let (old, target) = (vault_place(shared, &new.path)?, vault_place(shared, &path)?);
    if fs::symlink_metadata(&target).is_ok() {
        return Err(format!("There is a file called {file} already.").into());
    }
    fs::rename(old, target)?;
    shared.log("renamed", &new.path, &path);
    view(shared, &path)
}

pub fn delete(shared: &Shared, target: Target) -> Outcome {
    let _files = shared.files();
    let place = vault_place(shared, &target.path)?;
    if target.version.is_some() {
        read_to_change(shared, &target)?;
    }
    fs::remove_file(place)?;
    shared.log("deleted", "", &target.path);
    Ok(Value::Null)
}

#[derive(Deserialize)]
pub struct Readers {
    #[serde(flatten)]
    target: Target,
    /// Public keys or definitions
    readers: Vec<String>,
}

/// The team may have a rule about who gets access.
fn check_new_readers(
    shared: &Shared,
    readers: &[PublicKey],
    named: &[PublicKey],
) -> Result<(), Failure> {
    let _profiles = shared.profiles();
    Ok(slv_core::profiles::check_new_readers(readers, named)?)
}

/// Whoever gets access, the root environment of the profile gets it too.
pub fn grant(shared: &Shared, Readers { target, readers }: Readers) -> Outcome {
    let people = People::known(shared);
    let mut keys = keys_of(&readers)?;
    let vault = read_to_change(shared, &target)?.vault;
    check_new_readers(shared, &vault.list_accessors()?, &keys)?;
    let root = {
        let _profiles = shared.profiles();
        slv_core::profiles::get_active_root()
            .map_err(|error| format!("The root environment can't be read: {error}"))?
    };
    if let Some(root) = root {
        keys.push(key_of(&root.public_key)?);
    }
    let _files = shared.files();
    let mut vault = read_to_change(shared, &target)?.vault;
    let mut added = Vec::new();
    for key in &keys {
        if vault.share(key)? {
            added.push(people.name_of(key));
        }
    }
    for name in &added {
        shared.log("access for", name, &target.path);
    }
    Ok(json!({ "vault": view(shared, &target.path)?, "added": added }))
}

pub fn revoke(shared: &Shared, Readers { target, readers }: Readers) -> Outcome {
    let people = People::known(shared);
    let keys = keys_of(&readers)?;
    let _files = shared.files();
    let mut vault = read_to_change(shared, &target)?.vault;
    let removed = vault.revoke(&keys, true)?;
    if removed > 0 {
        for key in &keys {
            shared.log("no access for", people.name_of(key), &target.path);
        }
    }
    view(shared, &target.path)
}

#[derive(Deserialize)]
pub struct Secret {
    #[serde(flatten)]
    pub target: Target,
    pub name: String,
    /// Its value at this commit. Without one, that of today.
    pub commit: Option<String>,
}

impl Secret {
    fn value(&self, shared: &Shared) -> Result<Vec<u8>, Failure> {
        let path = &self.target.path;
        Ok(match &self.commit {
            Some(commit) => {
                let (_, vault) = history::open(shared, path, commit)?;
                vault.get_value(&self.name).map_err(history::explain)?
            }
            None => read(shared, path)?.vault.get_value(&self.name)?,
        })
    }

    /// For the terminal
    fn label(&self) -> String {
        match &self.commit {
            Some(commit) => {
                let commit: String = commit.chars().take(8).collect();
                format!("{} from {commit}", self.name)
            }
            None => self.name.clone(),
        }
    }
}

pub fn show(shared: &Shared, secret: Secret) -> Outcome {
    let value = secret.value(shared)?;
    shared.log("shown", secret.label(), &secret.target.path);
    Ok(match String::from_utf8(value) {
        Ok(text) => json!({ "value": text, "isText": true }),
        Err(error) => json!({ "value": STANDARD.encode(error.as_bytes()), "isText": false }),
    })
}

/// Puts a text into the clipboard without the page. If the user sits at another computer, only the
/// page can reach the right one, and also if this system has no program for that.
pub fn copy_text(text: &str) -> Value {
    match !browser::is_remote() && clipboard::write_with_program(text) {
        true => json!({ "isCopied": true }),
        false => json!({ "isCopied": false, "value": text }),
    }
}

pub fn copy(shared: &Shared, secret: Secret) -> Outcome {
    let value = secret.value(shared)?;
    let Ok(text) = String::from_utf8(value) else {
        return Err("This value isn't text, so it can't be copied.".into());
    };
    let result = copy_text(&text);
    shared.log("copied", secret.label(), &secret.target.path);
    Ok(result)
}

#[derive(Deserialize)]
pub struct NewValue {
    #[serde(flatten)]
    secret: Secret,
    /// Without one, the secret keeps the value that it has.
    value: Option<String>,
    /// The value of a file that isn't text, as Base64
    encoded: Option<String>,
    #[serde(default, rename = "isPlain")]
    is_plain: bool,
    /// Without it, only new secrets are possible.
    #[serde(default)]
    replace: bool,
}

pub fn put(shared: &Shared, new: NewValue) -> Outcome {
    let _files = shared.files();
    let Secret { target, name, .. } = &new.secret;
    let name = name.trim();
    let mut vault = read_to_change(shared, target)?.vault;
    let is_new = !vault.item_exists(name);
    if !is_new && !new.replace {
        let text = format!("There is a secret called {name} already.");
        return Err(Failure::new("exists", text));
    }
    let value = match (&new.value, &new.encoded) {
        (Some(value), _) => value.clone().into_bytes(),
        (None, Some(encoded)) => STANDARD
            .decode(encoded)
            .map_err(|error| error.to_string())?,
        (None, None) => vault.get_value(name)?,
    };
    vault.put(name, &value, !new.is_plain)?;
    shared.log(if is_new { "added" } else { "changed" }, name, &target.path);
    view(shared, &target.path)
}

#[derive(Deserialize)]
pub struct Names {
    #[serde(flatten)]
    target: Target,
    names: Vec<String>,
}

pub fn remove(shared: &Shared, Names { target, names }: Names) -> Outcome {
    let _files = shared.files();
    let mut vault = read_to_change(shared, &target)?.vault;
    vault.delete_items(&names)?;
    for name in &names {
        shared.log("removed", name, &target.path);
    }
    view(shared, &target.path)
}

/// Something that the user has pasted, dropped onto the page, or chosen in the folder.
#[derive(Deserialize)]
pub struct Source {
    text: Option<String>,
    encoded: Option<String>,
    file: Option<String>,
}

impl Source {
    fn read(&self, shared: &Shared) -> Result<Vec<u8>, Failure> {
        match self {
            Self {
                text: Some(text), ..
            } => Ok(text.clone().into_bytes()),
            Self {
                encoded: Some(encoded),
                ..
            } => Ok(STANDARD
                .decode(encoded)
                .map_err(|error| error.to_string())?),
            Self {
                file: Some(file), ..
            } => Ok(fs::read(files::find(shared, file)?)?),
            _ => Err("There is nothing to read.".into()),
        }
    }
}

#[derive(Deserialize)]
pub struct Import {
    #[serde(flatten)]
    target: Target,
    #[serde(flatten)]
    source: Source,
    /// Without it, secrets that exist already keep their values.
    #[serde(default)]
    replace: bool,
    /// Only look at what is in there.
    #[serde(default)]
    preview: bool,
}

pub fn import(shared: &Shared, import: Import) -> Outcome {
    let data = import.source.read(shared)?;
    let _files = shared.files();
    let mut vault = read_to_change(shared, &import.target)?.vault;
    if import.preview {
        let names = vault.names_in_import(&data)?.into_iter();
        let names = names.map(|name| json!({ "exists": vault.item_exists(&name), "name": name }));
        return Ok(json!({ "names": names.collect::<Vec<_>>() }));
    }
    let count = match import.replace {
        true => vault.import(&data, true, true)?,
        false => vault.import_missing(&data, true)?,
    };
    let what = if count == 1 {
        "1 secret".to_string()
    } else {
        format!("{count} secrets")
    };
    shared.log("imported", what, &import.target.path);
    Ok(json!({ "vault": view(shared, &import.target.path)?, "count": count }))
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// With dots in place of the secrets
    Conceal,
    Show,
    Copy,
    Write,
}

#[derive(Deserialize)]
pub struct Export {
    path: String,
    format: String,
    #[serde(default, rename = "isEncoded")]
    is_encoded: bool,
    #[serde(default, rename = "hasDetails")]
    has_details: bool,
    /// Only this secret
    name: Option<String>,
    mode: Mode,
}

pub fn export(shared: &Shared, export: Export) -> Outcome {
    let vault = read(shared, &export.path)?.vault;
    let format = Format::from_name(&export.format).ok_or("SLV doesn't know this format.")?;
    let mut entries = Vec::new();
    for (name, item) in vault.get_all_items()? {
        if export.name.as_ref().is_some_and(|only| *only != name) {
            continue;
        }
        let mut entry = Entry::new(&name, &item)?;
        if export.mode == Mode::Conceal && !item.is_plaintext() {
            entry.value = CONCEALED.into();
        } else if export.is_encoded {
            entry.value = STANDARD.encode(&entry.value).into_bytes();
        }
        entries.push(entry);
    }
    let text = export::export(format, &entries, export.has_details)?;
    let text = String::from_utf8_lossy(&text).into_owned();
    let what = export.name.unwrap_or_else(|| "all secrets".to_string());
    Ok(match export.mode {
        Mode::Copy => {
            let result = copy_text(&text);
            shared.log("copied", what, &export.path);
            result
        }
        mode => {
            if mode == Mode::Show {
                shared.log("shown", what, &export.path);
            }
            json!({ "text": text })
        }
    })
}

#[derive(Deserialize)]
pub struct KubernetesSecret {
    #[serde(flatten)]
    target: Target,
    #[serde(flatten)]
    source: Source,
}

pub fn take_kubernetes_secret(shared: &Shared, new: KubernetesSecret) -> Outcome {
    let data = new.source.read(shared)?;
    let _files = shared.files();
    let mut vault = read_to_change(shared, &new.target)?.vault;
    vault.update("", "", "", Some(&data))?;
    shared.log("imported", "a Kubernetes secret", &new.target.path);
    view(shared, &new.target.path)
}

#[derive(Deserialize)]
pub struct References {
    #[serde(flatten)]
    target: Target,
    file: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    preview: bool,
}

pub fn reference(shared: &Shared, new: References) -> Outcome {
    let file = files::find(shared, &new.file)?;
    let _files = shared.files();
    let mut vault = read_to_change(shared, &new.target)?.vault;
    let result = vault.ref_file(
        text_of(&file)?,
        new.name.trim(),
        new.replace,
        true,
        new.preview,
    );
    let result = result.map_err(|error| match error {
        VaultError::ItemNameRequired => Failure::from(
            "This file is neither YAML nor JSON, so it becomes one secret, which needs a name.",
        ),
        VaultError::ItemExistsAlready => Failure::new(
            "exists",
            format!("There is a secret called {} already.", new.name),
        ),
        error => error.into(),
    })?;
    if !new.preview && result.count > 0 {
        shared.log("moved here from", &new.file, &new.target.path);
    }
    Ok(json!({
        "text": result.content,
        "format": result.format,
        "count": result.count,
        "vault": view(shared, &new.target.path)?,
    }))
}

#[derive(Deserialize)]
pub struct Dereference {
    path: String,
    file: String,
    mode: Mode,
}

pub fn dereference(shared: &Shared, wanted: Dereference) -> Outcome {
    let file = files::find(shared, &wanted.file)?;
    let vault = read(shared, &wanted.path)?.vault;
    if wanted.mode == Mode::Conceal {
        // The references stand for the secrets. If one of them is wrong, that is known now.
        vault.deref(text_of(&file)?, true)?;
        let text = String::from_utf8_lossy(&fs::read(&file)?).into_owned();
        return Ok(json!({ "text": text }));
    }
    let _files = shared.files();
    let is_preview = wanted.mode != Mode::Write;
    let text = vault.deref(text_of(&file)?, is_preview)?;
    let what = if is_preview { "shown" } else { "written to" };
    shared.log(what, &wanted.file, &wanted.path);
    let text = String::from_utf8_lossy(&text).into_owned();
    Ok(if is_preview {
        json!({ "text": text })
    } else {
        Value::Null
    })
}
