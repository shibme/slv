//! Vault files, items, access wrapping, refs/derefs, and K8s secret import.

use crate::commons;
use crate::config;
use crate::crypto::{CryptoError, KeyType, PublicKey, SealedSecret, SecretKey, WrappedKey};
use crate::documents::{self, Kind, Node, Scalar};
use crate::dotenv;
use crate::download;
use crate::notices;
use base64::Engine;
use chrono::Utc;
use regex::bytes::Regex;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Mutex};
use thiserror::Error;

/// The first one is for new vaults.
const VAULT_FILE_NAME_ENDINGS: [&str; 3] = [".slv.yaml", ".slv.yml", ".slv"];
pub const VAULT_KEY_TYPE: KeyType = KeyType::Vault;
/// Tools that write to a cluster keep a copy of the whole resource in an annotation. For a secret,
/// that is a copy of all its values in plain text.
const RESOURCE_COPY_ANNOTATIONS: [&str; 3] = [
    "kubectl.kubernetes.io/last-applied-configuration",
    "kapp.k14s.io/original",
    "objectset.rio.cattle.io/applied",
];

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum VaultError {
    #[error("the folder for the vault can't be made")]
    DirPathCreation,
    #[error("this environment can't read the vault")]
    NotAccessible,
    #[error("the vault is locked")]
    Locked,
    #[error("the vault exists already")]
    Exists,
    #[error("there is no such vault")]
    NotFound,
    #[error("a vault can't be the reader of another vault")]
    CannotBeSharedWithVault,
    #[error(
        "{0:?} can't be the name of a secret: only letters, digits, `_`, `-` and `.` are possible, with at least one letter, digit or `_`, and no `..` at the start"
    )]
    InvalidItemName(String),
    #[error("a secret with this name exists already")]
    ItemExistsAlready,
    #[error("a file that is neither JSON nor YAML becomes one secret, which needs a name")]
    ItemNameRequired,
    #[error("there is no secret with this name")]
    ItemNotFound,
    #[error("the vault has no public key")]
    PublicKeyNotFound,
    #[error("only YAML, JSON or .env with a text for every name can be imported: {0}")]
    InvalidImportDataFormat(String),
    #[error("a vault for Kubernetes needs a name")]
    K8sNameRequired,
    #[error("the vault has no readers, so nobody can open it")]
    WrappedKeysNotFound,
    #[error("nobody could open the vault any more. Give somebody else access first")]
    LastReader,
    #[error("a vault at a web address can only be read")]
    NotWritable,
    #[error("the vault is in no Git repository, so it has no history")]
    NoHistory,
    #[error("there is no commit {0} in this repository")]
    CommitNotFound(String),
    #[error("there was no such vault at {0}")]
    NotFoundAt(String),
    #[error("{0}")]
    Message(String),
}

impl From<CryptoError> for VaultError {
    fn from(error: CryptoError) -> Self {
        VaultError::Message(error.to_string())
    }
}

#[derive(Clone, Debug, Default)]
pub struct VaultConfig {
    pub public_key: String,
    pub hash: bool,
    pub wrapped_keys: Vec<String>,
}

#[derive(Clone)]
pub struct VaultSpec {
    pub data: BTreeMap<String, String>,
    pub config: VaultConfig,
    writable: bool,
    path: String,
    public_key: Option<PublicKey>,
    secret_key: Arc<Mutex<Option<SecretKey>>>,
}

pub struct Vault {
    pub api_version: String,
    pub kind: String,
    /// Raw Kubernetes-style metadata map, preserving fields present in the file.
    pub metadata: Map<String, Value>,
    pub vault_type: String,
    pub spec: VaultSpec,
}

/// Kubernetes accepts the same names for the keys of a secret.
fn is_valid_item_name(name: &str) -> bool {
    name.contains(is_word)
        && name
            .chars()
            .all(|ch| is_word(ch) || matches!(ch, '-' | '.'))
        && !name.starts_with("..")
}

fn is_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

/// Matches `{{SLV.vault.item}}` for a pattern of the vault, with the item as the only group.
fn reference_regex(vault: &str) -> Regex {
    let pattern = format!(r"\{{\{{\s*(?:SLV|slv)\.{vault}\.([^{{}}\r\n]+?)\s*\}}\}}");
    Regex::new(&pattern).expect("valid reference regex")
}

pub fn is_vault_file_name(name: &str) -> bool {
    VAULT_FILE_NAME_ENDINGS
        .iter()
        .any(|end| name.ends_with(end))
}

/// The annotation that holds the values of a Kubernetes secret, if there is one. Up to v0.28.0,
/// SLV took such annotations over from the secret into the vault.
fn find_copy_of_secret(metadata: &Map<String, Value>) -> Option<&'static str> {
    let annotations = metadata.get("annotations")?;
    RESOURCE_COPY_ANNOTATIONS.into_iter().find(|name| {
        let text = annotations.get(name).and_then(Value::as_str);
        let copy = text.and_then(|text| serde_json::from_str::<Value>(text).ok());
        copy.is_some_and(|copy| {
            let has_values = |field| copy[field].as_object().is_some_and(|data| !data.is_empty());
            copy["kind"] == "Secret" && (has_values("data") || has_values("stringData"))
        })
    })
}

fn validate_and_update_metadata(
    metadata: &mut Map<String, Value>,
    path: &str,
) -> Result<(), VaultError> {
    if metadata
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .is_empty()
    {
        metadata.insert(
            "name".to_string(),
            Value::String(get_name_from_file_path(path)),
        );
    }
    let annotations = metadata
        .entry("annotations".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !annotations.is_object() {
        *annotations = Value::Object(Map::new());
    }
    if let Value::Object(annotations_map) = annotations {
        annotations_map.insert(
            config::K8S_LV_ANNOTATION_VERSION_KEY.to_string(),
            Value::String(config::VERSION.to_string()),
        );
    }
    let has_timestamp = matches!(
        metadata.get("creationTimestamp").and_then(Value::as_str),
        Some(value) if !value.is_empty() && value != "0001-01-01T00:00:00Z"
    );
    if !has_timestamp {
        metadata.insert(
            "creationTimestamp".to_string(),
            Value::String(Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        );
    }
    Ok(())
}

pub fn get_name_from_file_path(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let mut endings = VAULT_FILE_NAME_ENDINGS.iter();
    let stem = endings.find_map(|end| base.strip_suffix(end));
    stem.unwrap_or(base)
        .replace(|ch| !is_word(ch) && ch != '-', "_")
}

impl Vault {
    pub fn name(&self) -> String {
        self.metadata
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }

    pub fn namespace(&self) -> String {
        self.metadata
            .get("namespace")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }

    fn set_name(&mut self, name: &str) {
        self.metadata
            .insert("name".to_string(), Value::String(name.to_string()));
    }

    fn set_namespace(&mut self, namespace: &str) {
        self.metadata.insert(
            "namespace".to_string(),
            Value::String(namespace.to_string()),
        );
    }

    pub fn path(&self) -> &str {
        &self.spec.path
    }

    pub fn set_path(&mut self, path: &str) {
        self.spec.path = path.to_string();
    }

    /// False for a vault from the web.
    pub fn is_writable(&self) -> bool {
        self.spec.writable
    }

    pub fn is_locked(&self) -> bool {
        self.spec
            .secret_key
            .lock()
            .expect("secret key lock")
            .is_none()
    }

    pub fn lock(&mut self) {
        *self.spec.secret_key.lock().expect("secret key lock") = None;
    }

    pub fn new(
        vault_file: &str,
        name: &str,
        k8s_namespace: &str,
        hash: bool,
        quantum_safe: bool,
        public_keys: &[PublicKey],
    ) -> Result<Self, VaultError> {
        let mut vault_file = vault_file.to_string();
        if !is_vault_file_name(&vault_file) {
            vault_file.push_str(VAULT_FILE_NAME_ENDINGS[0]);
        }
        if commons::file_exists(&vault_file) {
            return Err(VaultError::Exists);
        }
        if let Some(parent) = Path::new(&vault_file).parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|_| VaultError::DirPathCreation)?;
        }
        let mut vault_secret_key = SecretKey::new(VAULT_KEY_TYPE)?;
        let vault_public_key = vault_secret_key.public_key(quantum_safe)?;
        let vault_pub_key_str = vault_public_key.to_slv_string()?;
        let vault_name = if name.is_empty() {
            get_name_from_file_path(&vault_file)
        } else {
            name.to_string()
        };
        let mut metadata = Map::new();
        metadata.insert("name".to_string(), Value::String(vault_name));
        if !k8s_namespace.is_empty() {
            metadata.insert(
                "namespace".to_string(),
                Value::String(k8s_namespace.to_string()),
            );
        }
        let spec = VaultSpec {
            data: BTreeMap::new(),
            config: VaultConfig {
                public_key: vault_pub_key_str,
                hash,
                wrapped_keys: Vec::new(),
            },
            writable: true,
            path: vault_file.clone(),
            public_key: Some(vault_public_key),
            secret_key: Arc::new(Mutex::new(Some(vault_secret_key))),
        };
        let mut vault = Vault {
            api_version: format!("{}/{}", config::K8S_LV_GROUP, config::K8S_LV_VERSION),
            kind: config::K8S_LV_KIND.to_string(),
            metadata,
            vault_type: String::new(),
            spec,
        };
        for public_key in public_keys {
            vault.share_without_commit(public_key)?;
        }
        vault.commit()?;
        Ok(vault)
    }

    /// Parse a vault from a Kubernetes-style JSON/YAML document value.
    pub fn from_value(value: &Value) -> Result<Self, VaultError> {
        let root = value
            .as_object()
            .ok_or_else(|| VaultError::Message("invalid vault document".to_string()))?;
        let mut vault = vault_from_value(root)?;
        vault.spec.writable = false;
        Ok(vault)
    }

    pub fn open(vault_file_or_url: &str) -> Result<Self, VaultError> {
        let (contents, writable) = if vault_file_or_url.starts_with("http://")
            || vault_file_or_url.starts_with("https://")
        {
            if download::is_exposed(vault_file_or_url) {
                notices::add(format!(
                    "the vault comes from {} without encryption, so others on the way can replace it. Use https:// instead",
                    download::server_of(vault_file_or_url)
                ));
            }
            let contents = download::get(vault_file_or_url, None)
                .map_err(|problem| VaultError::Message(problem.to_string()))?;
            if contents.is_empty() {
                return Err(VaultError::NotFound);
            }
            (contents, false)
        } else if !commons::file_exists(vault_file_or_url) {
            return Err(VaultError::NotFound);
        } else {
            let contents =
                fs::read(vault_file_or_url).map_err(|e| VaultError::Message(e.to_string()))?;
            (contents, true)
        };
        let root = commons::parse_yaml_value(&contents).map_err(VaultError::Message)?;
        let mut vault = Self::from_file_value(root)?;
        vault.spec.path = vault_file_or_url.to_string();
        vault.spec.writable = writable;
        vault.validate_and_update()?;
        if let Some(annotation) = find_copy_of_secret(&vault.metadata) {
            notices::add(format!(
                "{vault_file_or_url} contains the values of a Kubernetes secret in plain text, in the annotation {annotation}. \
                 Everyone who can read the file knows them, so replace these secrets. \
                 The annotation goes away as soon as SLV changes the vault, for example with `slv vault update`."
            ));
        }
        Ok(vault)
    }

    /// A file has either the layout of a Kubernetes resource, or only what would be its `spec`.
    fn from_file_value(root: Value) -> Result<Self, VaultError> {
        let root = root.as_object().cloned().unwrap_or_default();
        if root.get("spec").is_some_and(|spec| !spec.is_null()) {
            return vault_from_value(&root);
        }
        Ok(Vault {
            api_version: String::new(),
            kind: String::new(),
            metadata: Map::new(),
            vault_type: String::new(),
            spec: spec_from_value(&Value::Object(root))?,
        })
    }

    /// Reads an old version of a file as it is, without the additions of [`Self::open`]. The first
    /// versions of SLV had other names for two of the fields.
    pub(crate) fn from_old_file(contents: &[u8]) -> Result<Self, VaultError> {
        let mut root = commons::parse_yaml_value(contents).map_err(VaultError::Message)?;
        let rename = |object: &mut Value, old: &str, new: &str| {
            if let Some(fields) = object.as_object_mut()
                && !fields.contains_key(new)
                && let Some(value) = fields.remove(old)
            {
                fields.insert(new.to_string(), value);
            }
        };
        rename(&mut root, "vault", "spec");
        rename(&mut root, "slvSecrets", "slvData");
        if let Some(spec) = root.get_mut("spec") {
            rename(spec, "slvSecrets", "slvData");
        }
        let vault = Self::from_file_value(root)?;
        match vault.spec.config.public_key.is_empty() {
            true => Err(VaultError::PublicKeyNotFound),
            false => Ok(vault),
        }
    }

    fn validate_and_update(&mut self) -> Result<(), VaultError> {
        self.api_version = format!("{}/{}", config::K8S_LV_GROUP, config::K8S_LV_VERSION);
        self.kind = config::K8S_LV_KIND.to_string();
        validate_and_update_metadata(&mut self.metadata, &self.spec.path)?;
        if self.spec.config.public_key.is_empty() {
            return Err(VaultError::PublicKeyNotFound);
        }
        if self.spec.config.wrapped_keys.is_empty() {
            return Err(VaultError::WrappedKeysNotFound);
        }
        Ok(())
    }

    fn to_value(&self) -> Value {
        let mut root = Map::new();
        if !self.api_version.is_empty() {
            root.insert(
                "apiVersion".to_string(),
                Value::String(self.api_version.clone()),
            );
        }
        if !self.kind.is_empty() {
            root.insert("kind".to_string(), Value::String(self.kind.clone()));
        }
        root.insert("metadata".to_string(), Value::Object(self.metadata.clone()));
        if !self.vault_type.is_empty() {
            root.insert("type".to_string(), Value::String(self.vault_type.clone()));
        }
        let mut spec_map = Map::new();
        if !self.spec.data.is_empty() {
            let mut data = Map::new();
            for (key, value) in &self.spec.data {
                data.insert(key.clone(), Value::String(value.clone()));
            }
            spec_map.insert("slvData".to_string(), Value::Object(data));
        }
        let mut config_map = Map::new();
        config_map.insert(
            "publicKey".to_string(),
            Value::String(self.spec.config.public_key.clone()),
        );
        if self.spec.config.hash {
            config_map.insert("hash".to_string(), Value::Bool(true));
        }
        config_map.insert(
            "wrappedKeys".to_string(),
            Value::Array(
                self.spec
                    .config
                    .wrapped_keys
                    .iter()
                    .map(|key| Value::String(key.clone()))
                    .collect(),
            ),
        );
        spec_map.insert("slvConfig".to_string(), Value::Object(config_map));
        root.insert("spec".to_string(), Value::Object(spec_map));
        Value::Object(root)
    }

    fn commit(&mut self) -> Result<(), VaultError> {
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        self.validate_and_update()?;
        if let Some(Value::Object(annotations)) = self.metadata.get_mut("annotations") {
            annotations.retain(|name, _| !RESOURCE_COPY_ANNOTATIONS.contains(&name.as_str()));
        }
        let value = self.to_value();
        commons::write_to_yaml(&self.spec.path, &value).map_err(VaultError::Message)
    }

    /// Changes the vault and writes it. If one of the two fails, nothing has changed at all.
    fn change<T>(
        &mut self,
        change: impl FnOnce(&mut Self) -> Result<T, VaultError>,
    ) -> Result<T, VaultError> {
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        let before = (
            self.metadata.clone(),
            self.vault_type.clone(),
            self.spec.clone(),
        );
        let result = change(self).and_then(|value| self.commit().map(|()| value));
        if result.is_err() {
            (self.metadata, self.vault_type, self.spec) = before;
        }
        result
    }

    fn reload(&mut self) -> Result<(), VaultError> {
        let path = self.spec.path.clone();
        let fresh = Self::open(&path)?;
        let existing_secret = self
            .spec
            .secret_key
            .lock()
            .expect("secret key lock")
            .clone();
        self.api_version = fresh.api_version;
        self.kind = fresh.kind;
        self.metadata = fresh.metadata;
        self.vault_type = fresh.vault_type;
        self.spec = fresh.spec;
        if self
            .spec
            .secret_key
            .lock()
            .expect("secret key lock")
            .is_none()
        {
            *self.spec.secret_key.lock().expect("secret key lock") = existing_secret;
        }
        Ok(())
    }

    fn get_public_key(&mut self) -> Result<PublicKey, VaultError> {
        if let Some(public_key) = &self.spec.public_key {
            return Ok(public_key.clone());
        }
        if self.spec.config.public_key.is_empty() {
            return Err(VaultError::PublicKeyNotFound);
        }
        let public_key = PublicKey::from_string(&self.spec.config.public_key)?;
        self.spec.public_key = Some(public_key.clone());
        Ok(public_key)
    }

    pub fn unlock(&mut self, secret_key: &SecretKey) -> Result<(), VaultError> {
        self.unlock_with(&self.spec.config.wrapped_keys, secret_key)
    }

    /// Opens the vault with wrapped keys that can also come from another version of it.
    pub(crate) fn unlock_with<'a>(
        &self,
        wrapped_keys: impl IntoIterator<Item = &'a String>,
        secret_key: &SecretKey,
    ) -> Result<(), VaultError> {
        if !self.is_locked() {
            return Ok(());
        }
        let mut problem = None;
        for wrapped_key in wrapped_keys {
            let wrapped_key = WrappedKey::from_string(wrapped_key);
            match wrapped_key.and_then(|wrapped_key| secret_key.decrypt_key(&wrapped_key)) {
                Ok(vault_key) => {
                    *self.spec.secret_key.lock().expect("secret key lock") = Some(vault_key);
                    return Ok(());
                }
                Err(CryptoError::SecretKeyMismatch) => {}
                // It may be meant for somebody else, who uses a newer version of SLV.
                Err(error) => problem = Some(error),
            }
        }
        Err(problem.map_or(VaultError::NotAccessible, VaultError::from))
    }

    pub fn delete(&mut self) -> Result<(), VaultError> {
        fs::remove_file(&self.spec.path).map_err(|e| VaultError::Message(e.to_string()))
    }

    /// Older versions accepted more names. Items that have one can still be changed.
    fn check_item_name(&self, name: &str) -> Result<(), VaultError> {
        if !is_valid_item_name(name) && !self.item_exists(name) {
            return Err(VaultError::InvalidItemName(name.to_string()));
        }
        Ok(())
    }

    fn put_without_commit(
        &mut self,
        name: &str,
        value: &[u8],
        encrypt: bool,
    ) -> Result<(), VaultError> {
        self.check_item_name(name)?;
        let final_value = if encrypt {
            let public_key = self.get_public_key()?;
            public_key
                .encrypt_secret(value, self.spec.config.hash)?
                .to_slv_string()
        } else {
            String::from_utf8_lossy(value).into_owned()
        };
        self.spec.data.insert(name.to_string(), final_value);
        Ok(())
    }

    pub fn put(&mut self, name: &str, value: &[u8], encrypt: bool) -> Result<(), VaultError> {
        self.change(|vault| vault.put_without_commit(name, value, encrypt))
    }

    /// Whether an item of an old version can come back as it is, because it was encrypted for the
    /// same key that the vault has today.
    pub(crate) fn fits(&self, old: &VaultItem) -> bool {
        let sealed = SealedSecret::from_string(&old.raw_value);
        let own = PublicKey::from_string(&self.spec.config.public_key);
        old.plaintext
            || matches!((sealed, own), (Ok(sealed), Ok(own)) if sealed.is_encrypted_by(&own))
    }

    /// Gives items the values that they had in an old version of the vault, or brings them back. Who
    /// can read the vault doesn't change. As long as it still has the same key, nobody needs one.
    /// Otherwise the old version has to be open, and if it isn't, nothing has changed.
    pub fn restore(&mut self, names: &[String], old: &Vault) -> Result<(), VaultError> {
        self.change(|vault| {
            for name in names {
                let item = old.get(name)?;
                let value = match vault.fits(&item) {
                    true => item.raw_value,
                    false => {
                        let public_key = vault.get_public_key()?;
                        let hash = vault.spec.config.hash;
                        let sealed = public_key.encrypt_secret(&item.value()?, hash)?;
                        sealed.to_slv_string()
                    }
                };
                // The name was good enough before, even if it wouldn't be for a new item.
                vault.spec.data.insert(name.clone(), value);
            }
            Ok(())
        })
    }

    /// The names in a file that [`Self::import`] would add or replace.
    pub fn names_in_import(&self, import_data: &[u8]) -> Result<Vec<String>, VaultError> {
        Ok(self.read_import(import_data)?.into_keys().collect())
    }

    /// Returns how many values there were.
    pub fn import(
        &mut self,
        import_data: &[u8],
        force: bool,
        encrypt: bool,
    ) -> Result<usize, VaultError> {
        let values = self.read_import(import_data)?;
        if !force && let Some(name) = values.keys().find(|name| self.item_exists(name)) {
            return Err(VaultError::Message(format!(
                "the name {name} already exists"
            )));
        }
        self.put_all(&values, encrypt)
    }

    /// Leaves out what the vault has already. Returns how many values were new.
    pub fn import_missing(
        &mut self,
        import_data: &[u8],
        encrypt: bool,
    ) -> Result<usize, VaultError> {
        let mut values = self.read_import(import_data)?;
        values.retain(|name, _| !self.item_exists(name));
        self.put_all(&values, encrypt)
    }

    fn put_all(
        &mut self,
        values: &BTreeMap<String, Vec<u8>>,
        encrypt: bool,
    ) -> Result<usize, VaultError> {
        if values.is_empty() {
            return Ok(0);
        }
        self.change(|vault| {
            for (name, value) in values {
                vault.put_without_commit(name, value, encrypt)?;
            }
            Ok(values.len())
        })
    }

    /// Reads YAML or JSON, or lines like `NAME=value`.
    fn read_import(&self, data: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, VaultError> {
        let invalid = VaultError::InvalidImportDataFormat;
        let text = std::str::from_utf8(data).map_err(|_| invalid("it isn't UTF-8".to_string()))?;
        let values = match read_simple_map(text) {
            Some(values) => values?,
            None => {
                let values = dotenv::parse(text).map_err(invalid)?.into_iter();
                values.map(|(name, value)| (name, value.into())).collect()
            }
        };
        for name in values.keys() {
            self.check_item_name(name)?;
        }
        Ok(values)
    }

    pub fn item_exists(&self, name: &str) -> bool {
        self.spec.data.contains_key(name)
    }

    pub fn get_item_names(&self) -> Vec<String> {
        self.spec.data.keys().cloned().collect()
    }

    pub fn get(&self, name: &str) -> Result<VaultItem, VaultError> {
        let raw_value = self
            .spec
            .data
            .get(name)
            .cloned()
            .ok_or(VaultError::ItemNotFound)?;
        // A damaged value, or one from a newer version of SLV, must never pass for the secret itself.
        let mut plaintext = !SealedSecret::is_marked(&raw_value);
        let mut encrypted_at = None;
        let mut hash = String::new();
        if let Ok(sealed_secret) = SealedSecret::from_string(&raw_value) {
            plaintext = false;
            encrypted_at = Some(sealed_secret.encrypted_at());
            hash = sealed_secret.hash();
        }
        Ok(VaultItem {
            raw_value,
            plaintext,
            encrypted_at,
            hash,
            secret_key: Arc::clone(&self.spec.secret_key),
            value: Mutex::new(None),
        })
    }

    pub fn get_all_items(&self) -> Result<BTreeMap<String, VaultItem>, VaultError> {
        let mut items = BTreeMap::new();
        for name in self.spec.data.keys() {
            let item = self
                .get(name)
                .map_err(|err| VaultError::Message(format!("error retrieving '{name}': {err}")))?;
            items.insert(name.clone(), item);
        }
        Ok(items)
    }

    pub fn get_all_values(&self) -> Result<BTreeMap<String, Vec<u8>>, VaultError> {
        let mut values = BTreeMap::new();
        for name in self.spec.data.keys() {
            let item = self
                .get(name)
                .map_err(|err| VaultError::Message(format!("error retrieving '{name}': {err}")))?;
            let value = item
                .value()
                .map_err(|err| VaultError::Message(format!("error retrieving '{name}': {err}")))?;
            values.insert(name.clone(), value);
        }
        Ok(values)
    }

    pub fn get_value(&self, name: &str) -> Result<Vec<u8>, VaultError> {
        self.get(name)?.value()
    }

    pub fn delete_item(&mut self, name: &str) -> Result<(), VaultError> {
        self.delete_items(&[name.to_string()])
    }

    pub fn delete_items(&mut self, names: &[String]) -> Result<(), VaultError> {
        self.change(|vault| {
            for name in names {
                vault.spec.data.remove(name);
            }
            Ok(())
        })
    }

    fn has_reader(&self, public_key: &PublicKey) -> bool {
        let mut keys = self.spec.config.wrapped_keys.iter();
        keys.any(|key| {
            WrappedKey::from_string(key).is_ok_and(|key| key.is_encrypted_by(public_key))
        })
    }

    /// Returns whether that was necessary.
    fn share_without_commit(&mut self, public_key: &PublicKey) -> Result<bool, VaultError> {
        if self.is_locked() {
            return Err(VaultError::Locked);
        }
        if public_key.key_type() == VAULT_KEY_TYPE {
            return Err(VaultError::CannotBeSharedWithVault);
        }
        if self.has_reader(public_key) {
            return Ok(false);
        }
        let secret_key = self
            .spec
            .secret_key
            .lock()
            .expect("secret key lock")
            .clone()
            .ok_or(VaultError::Locked)?;
        let wrapped_key = public_key.encrypt_key(&secret_key)?;
        self.spec
            .config
            .wrapped_keys
            .push(wrapped_key.to_slv_string());
        Ok(true)
    }

    /// Returns whether that was necessary. If not, the file stays as it is.
    pub fn share(&mut self, public_key: &PublicKey) -> Result<bool, VaultError> {
        if self.spec.writable && !self.is_locked() && self.has_reader(public_key) {
            return Ok(false);
        }
        self.change(|vault| vault.share_without_commit(public_key))
    }

    /// Takes the access from environments, whichever of their keys is given, and returns how many
    /// keys of the vault have gone. The vault gets a new key, and all values are encrypted again.
    pub fn revoke(
        &mut self,
        public_keys: &[PublicKey],
        quantum_safe: bool,
    ) -> Result<usize, VaultError> {
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        if self.is_locked() {
            return Err(VaultError::Locked);
        }
        let loses_access = |reader: &PublicKey| {
            let mut keys = public_keys.iter();
            keys.any(|public_key| public_key.has_same_owner(reader))
        };
        let readers = self.list_accessors()?;
        let (removed, remaining): (Vec<_>, Vec<_>) = readers.into_iter().partition(loses_access);
        if removed.is_empty() {
            return Ok(0);
        }
        if remaining.is_empty() {
            return Err(VaultError::LastReader);
        }
        let items = self.get_all_items()?;
        let mut vault_key = SecretKey::new(VAULT_KEY_TYPE)?;
        let public_key = vault_key.public_key(quantum_safe)?;
        self.change(|vault| {
            vault.spec.config.public_key = public_key.to_slv_string()?;
            vault.spec.public_key = Some(public_key);
            let mut wrapped_keys = Vec::new();
            for reader in &remaining {
                wrapped_keys.push(reader.encrypt_key(&vault_key)?.to_slv_string());
            }
            vault.spec.config.wrapped_keys = wrapped_keys;
            for (name, item) in &items {
                vault.put_without_commit(name, &item.value()?, !item.is_plaintext())?;
            }
            // The items above still have the old one.
            vault.spec.secret_key = Arc::new(Mutex::new(Some(vault_key)));
            Ok(removed.len())
        })
    }

    pub fn list_accessors(&self) -> Result<Vec<PublicKey>, VaultError> {
        let mut accessors = Vec::new();
        for wrapped_key_str in &self.spec.config.wrapped_keys {
            let wrapped_key = WrappedKey::from_string(wrapped_key_str)?;
            accessors.push(wrapped_key.encrypted_by_public_key()?);
        }
        Ok(accessors)
    }

    pub fn is_accessible_by(&self, secret_key: &SecretKey) -> bool {
        let mut secret_key = secret_key.clone();
        let Ok(pq_public_key) = secret_key.public_key(true) else {
            return false;
        };
        let Ok(ecc_public_key) = secret_key.public_key(false) else {
            return false;
        };
        for wrapped_key_str in &self.spec.config.wrapped_keys {
            if let Ok(wrapped_key) = WrappedKey::from_string(wrapped_key_str)
                && (wrapped_key.is_encrypted_by(&ecc_public_key)
                    || wrapped_key.is_encrypted_by(&pq_public_key))
            {
                return true;
            }
        }
        false
    }

    /// Takes over the values of a secret, and what describes it. The rest of its metadata only
    /// means something in the cluster that it comes from.
    fn merge_k8s_secret(&mut self, secret: &Value) -> Result<(), VaultError> {
        let invalid = |what: &str| VaultError::Message(format!("invalid k8s secret{what}"));
        if !secret.is_object() {
            return Err(invalid(""));
        }
        if let Some(kind) = secret["kind"].as_str()
            && kind != "Secret"
        {
            return Err(invalid(&format!(": it is of the kind {kind}")));
        }
        for field in ["name", "namespace"] {
            if let Some(value) = secret["metadata"][field].as_str().filter(|v| !v.is_empty()) {
                self.metadata.insert(field.to_string(), value.into());
            }
        }
        for field in ["labels", "annotations"] {
            if let Some(values) = secret["metadata"][field].as_object() {
                let own = self.metadata.entry(field).or_insert(Value::Null);
                if !own.is_object() {
                    *own = Value::Object(Map::new());
                }
                own.as_object_mut().expect("a map").extend(values.clone());
            }
        }
        let mut values: BTreeMap<&String, Vec<u8>> = BTreeMap::new();
        for (key, value) in secret["data"].as_object().into_iter().flatten() {
            let encoded = value.as_str().or(value.is_null().then_some(""));
            let mut encoded = encoded.ok_or_else(|| invalid(" data"))?.to_string();
            encoded.retain(|ch| !matches!(ch, '\r' | '\n'));
            let decoded = base64::engine::general_purpose::STANDARD.decode(encoded);
            values.insert(
                key,
                decoded.map_err(|e| invalid(&format!(" data: {key}: {e}")))?,
            );
        }
        for (key, value) in secret["stringData"].as_object().into_iter().flatten() {
            let text = value.as_str().or(value.is_null().then_some(""));
            let text = text.ok_or_else(|| invalid(" stringData"))?;
            values.insert(key, text.as_bytes().to_vec());
        }
        let secret_type = secret["type"].as_str().unwrap_or("");
        if !values.is_empty() || !secret_type.is_empty() {
            self.vault_type = secret_type.to_string();
        }
        for (key, value) in values {
            self.put_without_commit(key, &value, true)?;
        }
        Ok(())
    }

    pub fn update(
        &mut self,
        name: &str,
        namespace: &str,
        secret_type: &str,
        k8_secret_content: Option<&[u8]>,
    ) -> Result<(), VaultError> {
        self.change(|vault| {
            vault.validate_and_update()?;
            if let Some(content) = k8_secret_content {
                let root = commons::parse_yaml_value(content).map_err(VaultError::Message)?;
                vault.merge_k8s_secret(&root)?;
            }
            if !name.is_empty() {
                vault.set_name(name);
            }
            if vault.name().is_empty() {
                return Err(VaultError::K8sNameRequired);
            }
            if !namespace.is_empty() {
                vault.set_namespace(namespace);
            }
            if !secret_type.is_empty() {
                vault.vault_type = secret_type.to_string();
            }
            Ok(())
        })
    }

    fn get_data_ref(&self, secret_name: &str) -> String {
        format!("{{{{SLV.{}.{}}}}}", self.name(), secret_name)
    }

    /// Puts the values of a file into the vault, and references in their place. Returns the new
    /// content of the file and the values, without having written anything yet.
    fn take_values(
        &mut self,
        data: &[u8],
        name: &str,
        force_update: bool,
        encrypt: bool,
    ) -> Result<(Referenced, Values), VaultError> {
        let kind = documents::kind_of(data);
        if kind == Kind::Text {
            if name.is_empty() {
                return Err(VaultError::ItemNameRequired);
            }
            if !force_update && self.item_exists(name) {
                return Err(VaultError::ItemExistsAlready);
            }
            self.put_without_commit(name, data, encrypt)?;
            let referenced = Referenced {
                content: self.get_data_ref(name),
                format: "",
                count: 1,
            };
            return Ok((referenced, Values::from([(name.into(), data.into())])));
        }
        let source = std::str::from_utf8(data).expect("YAML and JSON are UTF-8");
        let any_reference = reference_regex(r"[^{}\r\n]+");
        let mut values = Values::new();
        let mut references = Vec::new();
        let mut take = |path: &[String], value: &Scalar| -> Result<(), VaultError> {
            let is_empty_block = value.range.is_empty();
            if !value.is_text() || is_empty_block || any_reference.is_match(value.text.as_bytes()) {
                return Ok(());
            }
            let base_name = path.join("__").replace(|ch| !is_word(ch), "_");
            // Two different values must never get the same name, not even if older ones may go.
            let is_taken = |name: &str| match force_update {
                true => values.contains_key(name),
                false => self.item_exists(name),
            };
            let mut candidates = (1..).map(|number| format!("{base_name}_{number}"));
            let name = match is_taken(&base_name) {
                true => candidates.find(|name| !is_taken(name)).expect("endless"),
                false => base_name,
            };
            self.put_without_commit(&name, value.text.as_bytes(), encrypt)?;
            references.push((value.range.clone(), value.style, self.get_data_ref(&name)));
            values.insert(name, value.text.as_bytes().to_vec());
            Ok(())
        };
        let documents = documents::parse(source).map_err(VaultError::Message)?;
        let mut path: Vec<String> = Vec::from_iter((!name.is_empty()).then(|| name.to_string()));
        for document in &documents {
            document.visit_values(&mut path, &mut take)?;
        }
        let content = documents::replace_values(source, kind, &references);
        let referenced = Referenced {
            content: content.map_err(VaultError::Message)?,
            format: if kind == Kind::Json { "JSON" } else { "YAML" },
            count: references.len(),
        };
        Ok((referenced, values))
    }

    /// Moves the values of a file into the vault, which takes no key. With `dry_run`, nothing
    /// changes.
    pub fn ref_file(
        &mut self,
        file: &str,
        name: &str,
        force_update: bool,
        encrypt: bool,
        dry_run: bool,
    ) -> Result<Referenced, VaultError> {
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        let io_error = |error: std::io::Error| VaultError::Message(format!("{file}: {error}"));
        let data = fs::read(file).map_err(io_error)?;
        let same_file = |a: &str, b: &str| {
            let paths = (fs::canonicalize(a), fs::canonicalize(b));
            matches!(paths, (Ok(a), Ok(b)) if a == b)
        };
        if same_file(file, &self.spec.path) {
            let message = "a vault can't have references to itself";
            return Err(VaultError::Message(message.to_string()));
        }
        let result = self.take_values(&data, name, force_update, encrypt);
        let result = result.and_then(|(referenced, values)| {
            // A file that is one item as a whole has nothing around it that could matter.
            let loss = match referenced.format {
                "" => None,
                _ => self.find_loss(&data, &referenced.content, &values, Path::new(file)),
            };
            if let Some(loss) = loss {
                notices::add(format!(
                    "deref can't turn {file} into what it was before: {loss}"
                ));
            }
            if !dry_run && referenced.count > 0 {
                // A value must never be missing in both. So the vault comes first, but only if
                // the file can be written too.
                fs::File::options()
                    .write(true)
                    .open(file)
                    .map_err(io_error)?;
                let old_vault = fs::read(&self.spec.path).map_err(io_error)?;
                self.commit()?;
                if let Err(error) = commons::write_in_place(file, &referenced.content) {
                    let _ = commons::write_in_place(&self.spec.path, old_vault);
                    return Err(io_error(error));
                }
            }
            Ok(referenced)
        });
        self.reload()?;
        result
    }

    /// Why [`Self::deref`] could not turn a file with new references into what it was before.
    fn find_loss(
        &self,
        before: &[u8],
        with_references: &str,
        values: &Values,
        file: &Path,
    ) -> Option<String> {
        // Older references stay as they are, because their values may be out of reach.
        let deref = |content: &[u8]| {
            self.replace_references(content, file, |name| values.get(name).cloned().map(Ok))
        };
        let before = deref(before).ok()?;
        let result = deref(with_references.as_bytes());
        let changed = result.map_err(|error| error.to_string()).and_then(|after| {
            let before = std::str::from_utf8(&before).map_err(|error| error.to_string())?;
            let after = std::str::from_utf8(&after).map_err(|error| error.to_string())?;
            match before == after {
                true => Ok(Vec::new()),
                false => documents::changed_values(before, after),
            }
        });
        match changed {
            Ok(names) if names.is_empty() => None,
            Ok(names) => Some(format!("these values would change: {}", names.join(", "))),
            Err(error) => Some(format!("the result could not be read: {error}")),
        }
    }

    fn deref_content(&self, content: &[u8], file: &Path) -> Result<Vec<u8>, VaultError> {
        self.replace_references(content, file, |name| {
            // It could also be for another vault, whose name has a dot in it.
            let is_ours = self.item_exists(name) || name.chars().all(is_word);
            is_ours.then(|| self.get_value(name))
        })
    }

    /// Replaces the references of a text that have a value. All of them are looked for in the text
    /// itself, so what looks like a reference inside of a value stays as it is.
    fn replace_references(
        &self,
        content: &[u8],
        file: &Path,
        value_of: impl Fn(&str) -> Option<Result<Vec<u8>, VaultError>>,
    ) -> Result<Vec<u8>, VaultError> {
        let mut references = Vec::new();
        for captures in reference_regex(&regex::escape(&self.name())).captures_iter(content) {
            let place = captures.get(0).expect("the whole match");
            let Some(value) = value_of(&String::from_utf8_lossy(&captures[1])) else {
                continue;
            };
            let value = value.map_err(|error| {
                let reference = String::from_utf8_lossy(place.as_bytes());
                VaultError::Message(format!("{reference}: {error}"))
            })?;
            references.push((place.range(), value));
        }
        let as_text = |(range, value): &(Range<usize>, Vec<u8>)| {
            let value = String::from_utf8(value.clone()).ok()?;
            Some((range.clone(), value))
        };
        let texts: Option<Vec<_>> = references.iter().map(as_text).collect();
        if let (Ok(source), Some(references)) = (std::str::from_utf8(content), texts) {
            let kind = documents::kind_by_name(file, source);
            return Ok(documents::replace_parts(source, kind, &references).into_bytes());
        }
        let mut result = Vec::with_capacity(content.len());
        let mut position = 0;
        for (range, value) in references {
            result.extend_from_slice(&content[position..range.start]);
            result.extend_from_slice(&value);
            position = range.end;
        }
        result.extend_from_slice(&content[position..]);
        Ok(result)
    }

    /// Puts the values into a file, in place of the references. With `preview`, only the result
    /// is returned.
    pub fn deref(&self, file: &str, preview: bool) -> Result<Vec<u8>, VaultError> {
        if self.is_locked() {
            return Err(VaultError::Locked);
        }
        let io_error = |error: std::io::Error| VaultError::Message(format!("{file}: {error}"));
        let content = fs::read(file).map_err(io_error)?;
        let result = self.deref_content(&content, Path::new(file))?;
        if !preview && result != content {
            commons::write_in_place(file, &result).map_err(io_error)?;
        }
        Ok(result)
    }
}

/// The values that come from a file, by their names in the vault.
type Values = BTreeMap<String, Vec<u8>>;

/// What has become of a file whose values are in the vault now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Referenced {
    /// The new content of the file.
    pub content: String,
    /// `JSON`, `YAML`, or nothing if the file has become one item as a whole.
    pub format: &'static str,
    /// How many values were moved.
    pub count: usize,
}

pub struct VaultItem {
    raw_value: String,
    plaintext: bool,
    encrypted_at: Option<chrono::DateTime<Utc>>,
    hash: String,
    secret_key: Arc<Mutex<Option<SecretKey>>>,
    value: Mutex<Option<Vec<u8>>>,
}

impl VaultItem {
    pub fn value(&self) -> Result<Vec<u8>, VaultError> {
        if let Some(cached) = self.value.lock().expect("value lock").as_ref() {
            return Ok(cached.clone());
        }
        let result = if !self.is_plaintext() {
            let secret_key = self
                .secret_key
                .lock()
                .expect("secret key lock")
                .clone()
                .ok_or(VaultError::Locked)?;
            let sealed_secret = SealedSecret::from_string(&self.raw_value)?;
            secret_key.decrypt_secret(&sealed_secret)?
        } else {
            self.raw_value.as_bytes().to_vec()
        };
        *self.value.lock().expect("value lock") = Some(result.clone());
        Ok(result)
    }

    pub fn value_string(&self) -> Result<String, VaultError> {
        Ok(String::from_utf8_lossy(&self.value()?).into_owned())
    }

    pub fn is_plaintext(&self) -> bool {
        self.plaintext
    }

    pub fn encrypted_at(&self) -> Option<chrono::DateTime<Utc>> {
        self.encrypted_at
    }

    pub fn hash(&self) -> String {
        self.hash.clone()
    }

    pub fn raw_value(&self) -> &str {
        &self.raw_value
    }
}

fn spec_from_value(value: &Value) -> Result<VaultSpec, VaultError> {
    let root = value
        .as_object()
        .ok_or_else(|| VaultError::Message("invalid vault document".to_string()))?;
    let spec_obj = root
        .get("slvConfig")
        .map(|_| root)
        .or_else(|| root.get("spec").and_then(Value::as_object))
        .unwrap_or(root);
    let config_obj = spec_obj
        .get("slvConfig")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let public_key = config_obj
        .get("publicKey")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let hash = config_obj
        .get("hash")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut wrapped_keys = Vec::new();
    if let Some(Value::Array(keys)) = config_obj.get("wrappedKeys") {
        for key in keys {
            if let Some(key) = key.as_str() {
                wrapped_keys.push(key.to_string());
            } else {
                return Err(VaultError::Message("invalid wrappedKeys entry".to_string()));
            }
        }
    }
    let mut data = BTreeMap::new();
    if let Some(Value::Object(data_obj)) = spec_obj.get("slvData").or_else(|| root.get("slvData")) {
        for (key, value) in data_obj {
            let value_str = value
                .as_str()
                .ok_or_else(|| VaultError::Message("invalid slvData entry".to_string()))?;
            data.insert(key.clone(), value_str.to_string());
        }
    }
    Ok(VaultSpec {
        data,
        config: VaultConfig {
            public_key,
            hash,
            wrapped_keys,
        },
        writable: false,
        path: String::new(),
        public_key: None,
        secret_key: Arc::new(Mutex::new(None)),
    })
}

fn vault_from_value(root: &Map<String, Value>) -> Result<Vault, VaultError> {
    let api_version = root
        .get("apiVersion")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let kind = root
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let metadata = root
        .get("metadata")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let vault_type = root
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let spec_value = root.get("spec").cloned().unwrap_or(Value::Null);
    let spec = spec_from_value(&spec_value)?;
    Ok(Vault {
        api_version,
        kind,
        metadata,
        vault_type,
        spec,
    })
}

/// The names and values of a YAML or JSON file. The values stay as they are written there, so
/// `1.10` doesn't become `1.1`. Returns nothing if it isn't such a file at all.
fn read_simple_map(text: &str) -> Option<Result<BTreeMap<String, Vec<u8>>, VaultError>> {
    let documents = documents::parse(text).ok()?;
    let entries = match &documents[..] {
        [] => return Some(Ok(BTreeMap::new())),
        [Node::Map(entries)] => entries,
        _ => return None,
    };
    // A line like `MOTTO=hello: world` would be YAML as well.
    let is_line = |name: &Node| matches!(name, Node::Scalar(name) if name.text.contains('='));
    if entries.iter().any(|(name, _)| is_line(name)) {
        return None;
    }
    let invalid = VaultError::InvalidImportDataFormat;
    let read_entry = |(name, value): &(Node, Node)| {
        let (Node::Scalar(name) | Node::Alias(Some(name))) = name else {
            return Err(invalid("a name is no single text".to_string()));
        };
        let name = name.text.to_string();
        let value = match value {
            Node::Scalar(value) | Node::Alias(Some(value)) => value,
            _ => return Err(invalid(format!("the value of {name:?} is no single text"))),
        };
        let bytes = if value.is_null() {
            Vec::new()
        } else if value.tag.as_deref() == Some("binary") {
            let mut encoded = value.text.to_string();
            encoded.retain(|ch| !ch.is_whitespace());
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|error| invalid(format!("the value of {name:?}: {error}")))?
        } else {
            value.text.as_bytes().to_vec()
        };
        Ok((name, bytes))
    };
    Some(entries.iter().map(read_entry).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rewrite_go_vault_fixtures_is_byte_identical() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vaults");
        for name in ["ecc.slv.yaml", "pq-hashed.slv.yaml", "ref-source.slv.yaml"] {
            let original = fs::read(fixtures.join(name)).unwrap();
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join(name);
            fs::write(&path, &original).unwrap();
            let mut vault = Vault::open(path.to_str().unwrap()).unwrap();
            vault.commit().unwrap();
            let rewritten = fs::read(&path).unwrap();
            assert_eq!(
                String::from_utf8_lossy(&rewritten),
                String::from_utf8_lossy(&original),
                "rewrite mismatch for {name}"
            );
        }
    }

    #[test]
    fn a_damaged_secret_is_an_error_and_no_plaintext() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vaults");
        let mut vault = Vault::open(fixtures.join("ecc.slv.yaml").to_str().unwrap()).unwrap();
        let mut read = |value: &str| {
            let data = &mut vault.spec.data;
            data.insert("x".to_string(), value.to_string());
            let item = vault.get("x").unwrap();
            let sealed = !item.is_plaintext();
            *item.secret_key.lock().unwrap() = Some(SecretKey::new(KeyType::Vault).unwrap());
            (sealed, item.value_string().ok())
        };
        for damaged in [
            "SLV_VSS_",
            "SLV_VSS_AFLGWL75",
            "SLV_VSS_AFLG_AFLGWL75",
            "SLV_VSS",
        ] {
            assert_eq!(read(damaged), (true, None), "{damaged}");
        }
        for plain in [
            "",
            "x",
            "SLV_VSSX",
            "SLV_VPK_ABC",
            "slv_vss_abc",
            "SLV",
            "SLV_\u{1f511}SS_",
        ] {
            assert_eq!(read(plain), (false, Some(plain.to_string())), "{plain}");
        }
    }

    /// `kubectl apply` keeps a copy of the whole secret in an annotation.
    #[test]
    fn a_vault_never_takes_over_plain_values_from_the_metadata_of_a_secret() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("shop.slv.yaml");
        let path = path.to_str().unwrap();
        let mut reader = SecretKey::new(KeyType::Environment).unwrap();
        let reader_key = reader.public_key(false).unwrap();
        let mut vault = Vault::new(path, "", "", false, false, &[reader_key]).unwrap();
        vault
            .metadata
            .insert("labels".to_string(), json!({"a": "own", "b": "own"}));
        let created = vault.metadata["creationTimestamp"].clone();

        let encoded = base64::engine::general_purpose::STANDARD.encode("hunter2");
        let applied = json!({"kind": "Secret", "data": {"PASSWORD": encoded}}).to_string();
        let secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "type": "Opaque",
            "metadata": {
                "name": "web-shop",
                "namespace": "web",
                "labels": {"b": "secret", "c": "secret"},
                "annotations": {
                    "team": "blue",
                    "kubectl.kubernetes.io/last-applied-configuration": applied,
                    "kapp.k14s.io/original": applied,
                    "objectset.rio.cattle.io/applied": "H4sIAAAA",
                },
                "uid": "1",
                "resourceVersion": "7",
                "generation": 2,
                "creationTimestamp": "2020-01-01T00:00:00Z",
                "ownerReferences": [{"name": "x"}],
                "managedFields": [{"manager": "kubectl"}],
                "finalizers": ["x"],
            },
            "data": {"PASSWORD": encoded, "WRAPPED": "aHVu\ndGVyMg==\n", "EMPTY": null},
            "stringData": {"tls.crt": "certificate"},
        });
        let content = secret.to_string().into_bytes();
        vault.update("", "", "", Some(&content)).unwrap();

        let text = fs::read_to_string(path).unwrap();
        assert!(!text.contains(&encoded) && !text.contains("H4sI"), "{text}");
        let expected = json!({
            "name": "web-shop",
            "namespace": "web",
            "labels": {"a": "own", "b": "secret", "c": "secret"},
            "annotations": {"team": "blue", "slv.sh/version": config::VERSION},
            "creationTimestamp": created,
        });
        assert_eq!(Value::Object(vault.metadata.clone()), expected);
        let mut vault = Vault::open(path).unwrap();
        vault.unlock(&reader).unwrap();
        let values = vault.get_all_values().unwrap();
        let values: Vec<_> = values
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_slice()))
            .collect();
        assert_eq!(
            values,
            [
                ("EMPTY", &b""[..]),
                ("PASSWORD", b"hunter2"),
                ("WRAPPED", b"hunter2"),
                ("tls.crt", b"certificate"),
            ]
        );
        assert_eq!(vault.vault_type, "Opaque");

        // A secret without data still has a type.
        let secret = json!({"kind": "Secret", "type": "kubernetes.io/tls"}).to_string();
        vault.update("", "", "", Some(secret.as_bytes())).unwrap();
        assert_eq!(vault.vault_type, "kubernetes.io/tls");
        assert_eq!(vault.name(), "web-shop");
        for other in [&br#"{"kind": "ConfigMap", "data": {"A": "x"}}"#[..], b"[]"] {
            let error = vault.update("", "", "", Some(other)).unwrap_err();
            assert!(error.to_string().starts_with("invalid k8s secret"));
        }
    }

    /// Up to v0.28.0, such copies got into vaults. They are found, and go away with the next change.
    #[test]
    fn a_copy_of_a_secret_in_an_old_vault_is_found_and_removed() {
        let copy_of = |resource: Value| {
            let mut metadata = Map::new();
            let name = "kubectl.kubernetes.io/last-applied-configuration";
            let annotations = json!({name: resource.to_string(), "other": "x"});
            metadata.insert("annotations".to_string(), annotations);
            metadata
        };
        let values = json!({"A": "eA=="});
        for resource in [
            json!({"kind": "Secret", "data": values}),
            json!({"kind": "Secret", "stringData": values}),
        ] {
            assert!(find_copy_of_secret(&copy_of(resource)).is_some());
        }
        for harmless in [
            json!({"kind": "SLV", "spec": {"slvData": values}}),
            json!({"kind": "Secret", "data": {}}),
            json!("x"),
        ] {
            assert_eq!(find_copy_of_secret(&copy_of(harmless)), None);
        }
        assert_eq!(find_copy_of_secret(&Map::new()), None);

        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/vaults");
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("old.slv.yaml");
        fs::copy(fixtures.join("ecc.slv.yaml"), &path).unwrap();
        let mut vault = Vault::open(path.to_str().unwrap()).unwrap();
        vault.metadata = copy_of(json!({"kind": "Secret", "data": values}));
        let mut document = vault.to_value();
        commons::write_to_yaml(&path, &document).unwrap();

        let mut vault = Vault::open(path.to_str().unwrap()).unwrap();
        vault.commit().unwrap();
        document = commons::read_yaml_value(&path).unwrap();
        let annotations = &document["metadata"]["annotations"];
        assert_eq!(
            annotations,
            &json!({"other": "x", "slv.sh/version": config::VERSION})
        );
    }

    #[test]
    fn new_items_need_a_name_that_works_everywhere() {
        for name in [
            "A", "tls.crt", "my-key", "1abc", "_", ".hidden", "-x", "a..b",
        ] {
            assert!(is_valid_item_name(name), "{name}");
        }
        for name in [
            "",
            "-",
            ".",
            "..",
            "..x",
            "FOO=BAR",
            "a b",
            "x/y",
            "A\tB",
            "A\n",
            "\u{fc}",
            "a\x1b[31m",
        ] {
            assert!(!is_valid_item_name(name), "{name}");
        }
    }

    #[test]
    fn items_with_names_from_older_versions_stay_usable() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("v.slv.yaml");
        let path = path.to_str().unwrap();
        let mut reader = SecretKey::new(KeyType::Environment).unwrap();
        let mut other = SecretKey::new(KeyType::Environment).unwrap();
        let readers = [&mut reader, &mut other].map(|key| key.public_key(false).unwrap());
        let mut vault = Vault::new(path, "", "", false, false, &readers).unwrap();
        let error = vault.put("a b", b"x", true).unwrap_err();
        assert_eq!(error, VaultError::InvalidItemName("a b".to_string()));
        assert!(error.to_string().starts_with("\"a b\" can't be"));

        vault.spec.data.insert("a b".to_string(), "old".to_string());
        vault.put("a b", b"new", true).unwrap();
        vault.import(b"{\"a b\": \"newer\"}", true, true).unwrap();
        // All values are encrypted again when somebody loses access.
        vault.revoke(&readers[1..], false).unwrap();
        let mut vault = Vault::open(path).unwrap();
        vault.unlock(&reader).unwrap();
        assert_eq!(vault.get_value("a b").unwrap(), b"newer");
        vault.delete_item("a b").unwrap();
        assert!(vault.put("a b", b"x", true).is_err());
    }

    /// A vault that is called `v`, in a folder of its own.
    fn test_vault() -> (tempfile::TempDir, Vault) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("v.slv.yaml");
        let mut reader = SecretKey::new(KeyType::Environment).unwrap();
        let reader = reader.public_key(false).unwrap();
        let vault = Vault::new(path.to_str().unwrap(), "", "", false, false, &[reader]).unwrap();
        (temp, vault)
    }

    fn values_of(vault: &Vault) -> BTreeMap<String, String> {
        let values = vault.get_all_values().unwrap().into_iter();
        let to_text = |(name, value)| (name, String::from_utf8(value).unwrap());
        values.map(to_text).collect()
    }

    #[test]
    fn what_ref_takes_deref_gives_back() {
        let values = [
            "hello",
            "it's",
            "''",
            "say \"hi\"",
            "a: b",
            "a #b",
            "0123",
            "",
            " ",
            " x ",
            "true",
            "~",
            "- x",
            "{a}",
            "[",
            "&a",
            "*a",
            "!x",
            "%",
            "@",
            "`",
            "p\u{e4}ss",
            "\u{1f511}",
            "-----BEGIN-----\nabc\n-----END-----\n",
            "\n",
            "a\n\n  b\n",
            "a\r\nb",
            "\t",
            "\u{1}",
            "\u{85}",
            "\u{2028}",
            "\\d+",
            "ends with \\",
            "\\",
            "{{ not a reference }}",
            "{{SLV.v.other}",
            "$HOME",
            "<&>",
        ];
        // In JSON, these pass for a text that is written for the inside of quotes, or can't be read.
        let only_yaml = ["C:\\new\\table", "one\\ntwo", "\\\\server", "\u{7f}"];
        for format in ["json", "yaml"] {
            let values = values
                .iter()
                .chain(only_yaml.iter().filter(|_| format == "yaml"));
            let values: Vec<String> = values.map(|value| value.to_string()).collect();
            let original = json!({"list": values, "number": 1.5, "in": {"text": "x"}});
            let source = match format {
                "json" => serde_json::to_string_pretty(&original).unwrap(),
                _ => commons::marshal_yaml_value(&original).unwrap(),
            };
            let (temp, mut vault) = test_vault();
            let file = temp.path().join(format!("config.{format}"));
            fs::write(&file, &source).unwrap();
            let file = file.to_str().unwrap();
            let read = || {
                let content = fs::read(file).unwrap();
                match format {
                    "json" => serde_json::from_slice(&content).unwrap(),
                    _ => commons::parse_yaml_value(&content).unwrap(),
                }
            };

            let result = vault.ref_file(file, "", false, true, true).unwrap();
            assert_eq!(result.count, values.len() + 1);
            assert_eq!(fs::read_to_string(file).unwrap(), source);
            assert!(
                values_of(&vault).is_empty(),
                "a preview has changed the vault"
            );

            vault.ref_file(file, "", false, true, false).unwrap();
            assert_eq!(values_of(&vault)["list__0"], "hello");
            assert_eq!(read()["list"][1], "{{SLV.v.list__1}}");
            assert_eq!(read()["number"], 1.5);
            // Nothing is left to do.
            let again = vault.ref_file(file, "", false, true, false).unwrap();
            assert_eq!(again.count, 0);

            vault.deref(file, false).unwrap();
            assert_eq!(read(), original, "{format}");
        }
    }

    #[test]
    fn two_values_never_get_the_same_name() {
        let (temp, mut vault) = test_vault();
        let file = temp.path().join("c.yaml");
        let file = file.to_str().unwrap();
        let source = "a-b: one\na_b: two\na.b: three\na_b_1: four\n";
        for (force, first) in [(false, ""), (true, ""), (true, ""), (false, "_2")] {
            fs::write(file, source).unwrap();
            vault.ref_file(file, "", force, true, false).unwrap();
            let content = fs::read_to_string(file).unwrap();
            let expected = format!("a-b: '{{{{SLV.v.a_b{first}}}}}'\n");
            if first.is_empty() {
                assert!(content.starts_with(&expected), "{content}");
                assert_eq!(values_of(&vault).len(), 4);
            }
            assert_eq!(
                vault.deref(file, true).unwrap(),
                source
                    .replace(": ", ": '")
                    .replace('\n', "'\n")
                    .into_bytes()
            );
        }
        assert_eq!(values_of(&vault).len(), 8);
        // The old value is replaced, if that is wanted.
        fs::write(file, "a_b: new\n").unwrap();
        vault.ref_file(file, "", true, true, false).unwrap();
        assert_eq!(values_of(&vault)["a_b"], "new");
        assert_eq!(values_of(&vault).len(), 8);
    }

    #[test]
    fn a_file_without_structure_becomes_one_item() {
        let (temp, mut vault) = test_vault();
        let file = temp.path().join("token");
        let file = file.to_str().unwrap();
        for content in ["123456\n", "one line", "A=1\nB=2\n"] {
            fs::write(file, content).unwrap();
            let error = vault.ref_file(file, "", false, true, false).unwrap_err();
            assert_eq!(error, VaultError::ItemNameRequired);
            let error = vault.ref_file(file, "a b", false, true, false).unwrap_err();
            assert_eq!(error, VaultError::InvalidItemName("a b".to_string()));
            let result = vault
                .ref_file(file, "my.token-1", true, true, false)
                .unwrap();
            assert_eq!(result.content, "{{SLV.v.my.token-1}}");
            assert_eq!(fs::read_to_string(file).unwrap(), result.content);
            assert_eq!(vault.deref(file, false).unwrap(), content.as_bytes());
            assert_eq!(fs::read_to_string(file).unwrap(), content);
        }
        let error = vault
            .ref_file(file, "my.token-1", false, true, false)
            .unwrap_err();
        assert_eq!(error, VaultError::ItemExistsAlready);
        let own_path = vault.path().to_string();
        let error = vault
            .ref_file(&own_path, "x", false, true, false)
            .unwrap_err();
        assert!(error.to_string().contains("references to itself"));
        assert_eq!(values_of(&vault).len(), 1);
    }

    /// If the file stays as it is, so does the vault.
    #[test]
    fn ref_knows_what_deref_would_change() {
        let find_loss = |name: &str, source: &str| {
            let (_temp, mut vault) = test_vault();
            vault.put("known", b"C:\\new", true).unwrap();
            // It takes no key.
            let mut vault = Vault::open(vault.path()).unwrap();
            assert!(vault.is_locked());
            let source = source.as_bytes();
            let (taken, values) = vault.take_values(source, "", false, true).unwrap();
            vault.find_loss(source, &taken.content, &values, Path::new(name))
        };
        let changed = "these values would change: list.1, text";
        for (name, source, loss) in [
            (
                "c.json",
                r#"{"list": ["x", "one\\ntwo"], "ok": "x", "text": "C:\\new"}"#,
                Some(changed),
            ),
            (
                "c.json",
                r#"{"a": "C:\\Users", "b": "say \"hi\"\n", "c": "\u00e4"}"#,
                None,
            ),
            (
                "c.yaml",
                "a: C:\\new # why\nb: it's\nc: |\n  1\n  2\n",
                None,
            ),
            // This one was a reference before.
            ("c.json", r#"{"a": "{{SLV.v.known}}", "b": "x"}"#, None),
            ("settings", "a: b # why\nb: 1.10\n", None),
        ] {
            assert_eq!(find_loss(name, source).as_deref(), loss, "{source}");
        }
        // Without an extension, nobody knows that this is YAML.
        let loss = find_loss("settings", "a: it's\nb: [1, two]\n").unwrap();
        assert!(loss.starts_with("the result could not be read"), "{loss}");
    }

    #[cfg(unix)]
    #[test]
    fn ref_changes_both_files_or_none() {
        use std::os::unix::fs::PermissionsExt;
        let (temp, mut vault) = test_vault();
        let file = temp.path().join("c.yaml");
        fs::write(&file, "password: hunter2\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
        let before = fs::read(vault.path()).unwrap();
        // The administrator may write everywhere.
        if fs::File::options().write(true).open(&file).is_ok() {
            return;
        }
        let file = file.to_str().unwrap();
        let error = vault.ref_file(file, "", false, true, false).unwrap_err();
        assert!(error.to_string().starts_with(file), "{error}");
        assert_eq!(fs::read(vault.path()).unwrap(), before);
        assert!(values_of(&vault).is_empty());
    }

    #[test]
    fn references_are_replaced_once_and_only_for_this_vault() {
        let (temp, mut vault) = test_vault();
        for (name, value) in [
            ("a", "<{{SLV.v.b}}>"),
            ("b", "B"),
            ("tls.crt", "CRT"),
            ("my-key", "KEY"),
        ] {
            vault.put(name, value.as_bytes(), true).unwrap();
        }
        vault.put("binary", b"\xff\x00", true).unwrap();
        let file = temp.path().join("f.txt");
        let deref = |content: &[u8]| {
            fs::write(&file, content).unwrap();
            vault.deref(file.to_str().unwrap(), true)
        };
        let text = "{{SLV.v.a}} {{ slv.v.b }} {{SLV.v.tls.crt}} {{SLV.v.my-key}} {{SLV.v.other.x}} {{SLV.w.b}} {{SLV.v.b}";
        let expected = "<{{SLV.v.b}}> B CRT KEY {{SLV.v.other.x}} {{SLV.w.b}} {{SLV.v.b}";
        let result = deref(text.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(result).unwrap(), expected);
        assert_eq!(deref(b"{{SLV.v.binary}}").unwrap(), b"\xff\x00");
        let result = deref(b"\xfe{{SLV.v.binary}}{{SLV.v.b}}\n").unwrap();
        assert_eq!(result, b"\xfe\xff\x00B\n");
        let error = deref(b"{{SLV.v.b}} {{SLV.v.missing}}").unwrap_err();
        let expected = "{{SLV.v.missing}}: there is no secret with this name";
        assert_eq!(error.to_string(), expected);
    }

    #[test]
    fn imported_values_stay_as_they_are_written() {
        let (_temp, mut vault) = test_vault();
        let yaml = "FLOAT: 1.10\nHEX: 0x1F\nBIG: 123456789012345678901234567890\nEXP: 1e10\nPLUS: +4912345\n\
                    ZERO: 00123\nYES: yes\nTRUE: True\nNULL_: null\nEMPTY:\nDATE: 2024-01-01\nQUOTED: \"null\"\n\
                    PEM: |\n  one\n  two\nONCE: &x secret\nTWICE: *x\nBIN: !!binary |\n  aGk=\n1: number\n";
        assert_eq!(vault.import(yaml.as_bytes(), false, true), Ok(17));
        let json = br#"{"J1": 1.10, "J2": 12345678901234567890123, "J3": true, "J4": 1E5, "J5": null, "J6": "\ud83d\ude00"}"#;
        assert_eq!(vault.import(json, false, true), Ok(6));
        let expected = [
            ("1", "number"),
            ("BIG", "123456789012345678901234567890"),
            ("BIN", "hi"),
            ("DATE", "2024-01-01"),
            ("EMPTY", ""),
            ("EXP", "1e10"),
            ("FLOAT", "1.10"),
            ("HEX", "0x1F"),
            ("J1", "1.10"),
            ("J2", "12345678901234567890123"),
            ("J3", "true"),
            ("J4", "1E5"),
            ("J5", ""),
            ("J6", "\u{1f600}"),
            ("NULL_", ""),
            ("ONCE", "secret"),
            ("PEM", "one\ntwo\n"),
            ("PLUS", "+4912345"),
            ("QUOTED", "null"),
            ("TRUE", "True"),
            ("TWICE", "secret"),
            ("YES", "yes"),
            ("ZERO", "00123"),
        ];
        let expected = expected.map(|(name, value)| (name.to_string(), value.to_string()));
        assert_eq!(values_of(&vault), BTreeMap::from(expected));
    }

    #[test]
    fn an_import_works_as_a_whole_or_not_at_all() {
        let (_temp, mut vault) = test_vault();
        // YAML would read this as well, but with the name `MOTTO=hello`.
        assert_eq!(vault.import(b"MOTTO=hello: world\n", false, true), Ok(1));
        assert_eq!(values_of(&vault)["MOTTO"], "hello: world");
        assert_eq!(vault.import(b"", false, true), Ok(0));
        for (data, expected) in [
            (&b"MOTTO: x\nA: 1\n"[..], "the name MOTTO already exists"),
            (b"A: 1\nB: [1]\n", "the value of \"B\" is no single text"),
            (b"A:\n  B: 1\n", "the value of \"A\" is no single text"),
            (
                b"{\"A\": {\"B\": 1}}",
                "the value of \"A\" is no single text",
            ),
            (b"A: 1\na b: 2\n", "\"a b\" can't be the name of a secret"),
            (b"A=1\na b=2\n", "\"a b\" can't be the name of a secret"),
            (b"A=1\nB\n", "line 2: there is no `=`"),
            (b"A=\xff\n", "it isn't UTF-8"),
        ] {
            let error = vault.import(data, false, true).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
        assert_eq!(vault.import_missing(b"MOTTO: y\nA: 1\n", true), Ok(1));
        assert_eq!(vault.get_value("MOTTO").unwrap(), b"hello: world");
        assert_eq!(vault.import_missing(b"MOTTO: y\nA: 1\n", true), Ok(0));
        assert_eq!(vault.import(b"MOTTO: x\nA: 1\n", true, true), Ok(2));
        assert_eq!(values_of(&vault).len(), 2);
    }

    #[test]
    fn a_key_that_nobody_can_read_locks_nobody_else_out() {
        let (_temp, mut vault) = test_vault();
        let mut reader = SecretKey::new(KeyType::Environment).unwrap();
        vault.share(&reader.public_key(false).unwrap()).unwrap();
        let mut bytes = commons::decode(vault.spec.config.wrapped_keys[0].split_at(8).1).unwrap();
        bytes[0] = 9;
        vault.spec.config.wrapped_keys[0] = format!("SLV_EWK_{}", commons::encode(&bytes));
        vault.lock();
        let mut stranger = SecretKey::new(KeyType::Environment).unwrap();
        let error = vault.unlock(&stranger).unwrap_err().to_string();
        assert_eq!(error, "a newer version of SLV has made this");
        vault.unlock(&reader).unwrap();
        let stranger_key = stranger.public_key(false).unwrap();
        assert!(vault.share(&stranger_key).unwrap());
        assert!(!vault.share(&stranger_key).unwrap());
        // Nobody may lose access by accident.
        assert!(vault.revoke(&[stranger_key], false).is_err());
        assert_eq!(vault.spec.config.wrapped_keys.len(), 3);
    }

    #[test]
    fn whoever_loses_access_loses_it_with_every_key() {
        let (_temp, mut vault) = test_vault();
        vault.put("A", b"1", true).unwrap();
        let mut keys = [(); 2].map(|()| SecretKey::new(KeyType::Environment).unwrap());
        let [bob, eve] = keys
            .each_mut()
            .map(|key| [false, true].map(|quantum_safe| key.public_key(quantum_safe).unwrap()));
        for key in bob.iter().chain(&eve[..1]) {
            vault.share(key).unwrap();
        }
        let before = fs::read(vault.path()).unwrap();
        let mut stranger = SecretKey::new(KeyType::Environment).unwrap();
        let stranger = stranger.public_key(true).unwrap();
        assert_eq!(vault.revoke(&[stranger], true), Ok(0));
        assert_eq!(fs::read(vault.path()).unwrap(), before);
        // Bob has two keys, and Eve is known by the other one of hers.
        assert_eq!(vault.revoke(&[bob[1].clone(), eve[1].clone()], true), Ok(3));
        let mut vault = Vault::open(vault.path()).unwrap();
        for key in &keys {
            assert_eq!(vault.unlock(key), Err(VaultError::NotAccessible));
        }
    }

    #[test]
    fn a_change_that_fails_leaves_no_trace() {
        let (temp, mut vault) = test_vault();
        vault.put("A", b"1", true).unwrap();
        let mut bob = SecretKey::new(KeyType::Environment).unwrap();
        let bob = [bob.public_key(false).unwrap()];
        vault.share(&bob[0]).unwrap();
        let reader = vault.list_accessors().unwrap().remove(0);
        let before = fs::read(vault.path()).unwrap();
        let error = vault.revoke(&[reader, bob[0].clone()], false).unwrap_err();
        assert_eq!(error, VaultError::LastReader);
        assert_eq!(fs::read(vault.path()).unwrap(), before);

        // Nobody can write into a folder that doesn't exist.
        let path = vault.path().to_string();
        let missing = temp.path().join("missing/v.slv.yaml");
        vault.set_path(missing.to_str().unwrap());
        assert!(vault.put("B", b"2", true).is_err());
        assert!(vault.import(b"C: 3", false, true).is_err());
        assert!(vault.delete_item("A").is_err());
        assert!(vault.revoke(&bob, false).is_err());
        assert!(vault.update("other", "x", "y", None).is_err());
        assert_eq!(vault.get_item_names(), ["A"]);
        assert_eq!(vault.get_value("A").unwrap(), b"1");
        assert_eq!(
            (vault.name().as_str(), vault.namespace().as_str()),
            ("v", "")
        );
        assert_eq!(vault.list_accessors().unwrap().len(), 2);
        vault.set_path(&path);
        vault.put("B", b"2", true).unwrap();
        assert_eq!(
            values_of(
                &Vault::open(&path)
                    .map(|mut opened| {
                        opened.spec.secret_key = Arc::clone(&vault.spec.secret_key);
                        opened
                    })
                    .unwrap()
            )
            .len(),
            2
        );
    }

    #[test]
    fn a_vault_is_called_like_its_file() {
        for (path, name) in [
            ("/x/my-app.slv.yaml", "my-app"),
            ("my.app.slv.yml", "my_app"),
            ("My App.slv.yaml", "My_App"),
            ("a\\b.slv", "b"),
            ("https://example.com/x/web-shop.slv.yaml", "web-shop"),
        ] {
            assert_eq!(get_name_from_file_path(path), name);
        }
    }
}
