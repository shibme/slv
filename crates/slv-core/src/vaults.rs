//! Vault files, items, access wrapping, refs/derefs, and K8s secret import.

use crate::commons;
use crate::config;
use crate::crypto::{CryptoError, KeyType, PublicKey, SealedSecret, SecretKey, WrappedKey};
use base64::Engine;
use chrono::Utc;
use regex::Regex;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use thiserror::Error;

pub const VAULT_FILE_NAME_RAW_EXT: &str = config::APP_NAME_LOWERCASE;
pub const VAULT_FILE_NAME_DESIRED_EXT: &str = ".slv.yaml";
pub const VAULT_KEY_TYPE: KeyType = KeyType::Vault;
const SECRET_NAME_PATTERN: &str = r"([A-Za-z0-9_]+)";
const VAULT_NAME_PATTERN: &str = r"([a-zA-Z0-9_-]+)";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum VaultError {
    #[error("error in creating a new vault directory path")]
    DirPathCreation,
    #[error("vault is not accessible by the environment")]
    NotAccessible,
    #[error("the vault is currently locked")]
    Locked,
    #[error("vault exists already")]
    Exists,
    #[error("vault not found")]
    NotFound,
    #[error("vault cannot be shared with another vault")]
    CannotBeSharedWithVault,
    #[error(
        "invalid name format [name must start with a letter and can only contain letters, numbers and underscores]"
    )]
    InvalidItemName,
    #[error("item exists already for the given name")]
    ItemExistsAlready,
    #[error("no item found for the given name")]
    ItemNotFound,
    #[error("vault public key not found")]
    PublicKeyNotFound,
    #[error(
        "invalid reference format. references must follow the pattern {{SLV.<vault_name>.<secret_name>}} to allow dereferencing"
    )]
    InvalidReferenceFormat,
    #[error(
        "invalid import data format - expected a map of string to string [secretName: secretValue] in YAML/JSON/ENV format"
    )]
    InvalidImportDataFormat,
    #[error("k8s resource name is required for a k8s compatible SLV vault")]
    K8sNameRequired,
    #[error("vault wrapped keys not found - vault will be inaccessible by any environment")]
    WrappedKeysNotFound,
    #[error("vault is not writable")]
    NotWritable,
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

fn secret_name_regex() -> Regex {
    Regex::new(SECRET_NAME_PATTERN).expect("valid secret name regex")
}

fn unsupported_secret_name_char_regex() -> Regex {
    Regex::new(r"[^A-Za-z0-9_]").expect("valid unsupported char regex")
}

fn secret_ref_regex() -> Regex {
    let pattern = format!(
        r"\{{\{{\s*(SLV|slv)\.{}\.{}\s*\}}\}}",
        VAULT_NAME_PATTERN, SECRET_NAME_PATTERN
    );
    Regex::new(&pattern).expect("valid secret ref regex")
}

fn is_valid_vault_file_name(file_name: &str) -> bool {
    file_name.ends_with(&format!(".{VAULT_FILE_NAME_RAW_EXT}"))
        || file_name.ends_with(".slv.yaml")
        || file_name.ends_with(".slv.yml")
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
    let stripped = if let Some(stem) = base.strip_suffix(".slv.yaml") {
        stem
    } else if let Some(stem) = base.strip_suffix(".slv.yml") {
        stem
    } else if let Some(stem) = base.strip_suffix(".slv") {
        stem
    } else {
        base
    };
    unsupported_secret_name_char_regex()
        .replace_all(stripped, "_")
        .into_owned()
        .replace('.', "_")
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
        if !is_valid_vault_file_name(&vault_file) {
            vault_file.push_str(VAULT_FILE_NAME_DESIRED_EXT);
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
            vault.share_with_commit(public_key, false)?;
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
            let headers = vec![("User-Agent".to_string(), config::user_agent())];
            let contents = commons::get_url_contents(vault_file_or_url, &headers)
                .map_err(VaultError::Message)?;
            (contents, false)
        } else if !commons::file_exists(vault_file_or_url) {
            return Err(VaultError::NotFound);
        } else {
            let contents =
                fs::read(vault_file_or_url).map_err(|e| VaultError::Message(e.to_string()))?;
            (contents, true)
        };
        let root = commons::parse_yaml_value(&contents).map_err(VaultError::Message)?;
        let root_obj = root.as_object().cloned().unwrap_or_default();
        let full_vault = root_obj.get("spec").is_some_and(|v| !v.is_null());
        let mut vault = if full_vault {
            vault_from_value(&root_obj)?
        } else {
            let spec = spec_from_value(&Value::Object(root_obj))?;
            Vault {
                api_version: String::new(),
                kind: String::new(),
                metadata: Map::new(),
                vault_type: String::new(),
                spec,
            }
        };
        vault.spec.path = vault_file_or_url.to_string();
        vault.spec.writable = writable;
        vault.validate_and_update()?;
        Ok(vault)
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
        let value = self.to_value();
        commons::write_to_yaml(&self.spec.path, &value).map_err(VaultError::Message)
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
        if !self.is_locked() {
            return Ok(());
        }
        for wrapped_key_str in &self.spec.config.wrapped_keys {
            let wrapped_key = WrappedKey::from_string(wrapped_key_str)?;
            if let Ok(decrypted_key) = secret_key.decrypt_key(&wrapped_key) {
                *self.spec.secret_key.lock().expect("secret key lock") = Some(decrypted_key);
                return Ok(());
            }
        }
        Err(VaultError::NotAccessible)
    }

    pub fn delete(&mut self) -> Result<(), VaultError> {
        fs::remove_file(&self.spec.path).map_err(|e| VaultError::Message(e.to_string()))
    }

    fn put_without_commit(
        &mut self,
        name: &str,
        value: &[u8],
        encrypt: bool,
    ) -> Result<(), VaultError> {
        if !secret_name_regex().is_match(name) {
            return Err(VaultError::InvalidItemName);
        }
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
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        self.put_without_commit(name, value, encrypt)?;
        self.commit()
    }

    pub fn import(
        &mut self,
        import_data: &[u8],
        force: bool,
        encrypt: bool,
    ) -> Result<(), VaultError> {
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        let data_map: BTreeMap<String, String> = match parse_import_map(import_data) {
            Ok(map) => map,
            Err(_) => parse_dotenv(import_data).map_err(|_| VaultError::InvalidImportDataFormat)?,
        };
        if !force {
            for name in data_map.keys() {
                if self.item_exists(name) {
                    return Err(VaultError::Message(format!(
                        "the name {name} already exists"
                    )));
                }
            }
        }
        for (name, value) in data_map {
            self.put_without_commit(&name, value.as_bytes(), encrypt)?;
        }
        self.commit()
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
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        for name in names {
            self.spec.data.remove(name);
        }
        self.commit()
    }

    fn share_with_commit(
        &mut self,
        public_key: &PublicKey,
        commit: bool,
    ) -> Result<bool, VaultError> {
        if self.is_locked() {
            return Err(VaultError::Locked);
        }
        if public_key.key_type() == VAULT_KEY_TYPE {
            return Err(VaultError::CannotBeSharedWithVault);
        }
        for wrapped_key_str in &self.spec.config.wrapped_keys {
            let wrapped_key = WrappedKey::from_string(wrapped_key_str)?;
            if wrapped_key.is_encrypted_by(public_key) {
                return Ok(false);
            }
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
        if commit {
            self.commit()?;
        }
        Ok(true)
    }

    pub fn share(&mut self, public_key: &PublicKey) -> Result<bool, VaultError> {
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        self.share_with_commit(public_key, true)
    }

    pub fn revoke(
        &mut self,
        public_keys: &[PublicKey],
        quantum_safe: bool,
    ) -> Result<(), VaultError> {
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        let items = self.get_all_items()?;
        for item in items.values() {
            item.value()?;
        }
        let accessors = self.list_accessors()?;
        let mut new_accessors = Vec::new();
        for accessor in &accessors {
            let accessor_str = accessor.to_slv_string()?;
            let mut found = false;
            for public_key in public_keys {
                if public_key.to_slv_string()? == accessor_str {
                    found = true;
                    break;
                }
            }
            if !found {
                new_accessors.push(accessor.clone());
            }
        }
        if new_accessors.len() == accessors.len() {
            return Ok(());
        }
        let mut vault_secret_key = SecretKey::new(VAULT_KEY_TYPE)?;
        let vault_public_key = vault_secret_key.public_key(quantum_safe)?;
        self.spec.config.public_key = vault_public_key.to_slv_string()?;
        self.spec.public_key = Some(vault_public_key);
        *self.spec.secret_key.lock().expect("secret key lock") = Some(vault_secret_key.clone());
        self.spec.config.wrapped_keys = Vec::new();
        for accessor in new_accessors {
            let wrapped_key = accessor.encrypt_key(&vault_secret_key)?;
            self.spec
                .config
                .wrapped_keys
                .push(wrapped_key.to_slv_string());
        }
        for (name, item) in &items {
            let value = item.value()?;
            self.put_without_commit(name, &value, !item.is_plaintext())?;
        }
        self.commit()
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

    pub fn update(
        &mut self,
        name: &str,
        namespace: &str,
        secret_type: &str,
        k8_secret_content: Option<&[u8]>,
    ) -> Result<(), VaultError> {
        if !self.spec.writable {
            return Err(VaultError::NotWritable);
        }
        self.validate_and_update()?;
        if let Some(content) = k8_secret_content {
            let root = commons::parse_yaml_value(content).map_err(VaultError::Message)?;
            let root_obj = root
                .as_object()
                .ok_or_else(|| VaultError::Message("invalid k8s secret".to_string()))?;
            let metadata = root_obj
                .get("metadata")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            self.metadata = metadata;
            let mut secret_data: BTreeMap<String, Vec<u8>> = BTreeMap::new();
            if let Some(Value::Object(data)) = root_obj.get("data") {
                for (key, value) in data {
                    let encoded = value.as_str().ok_or_else(|| {
                        VaultError::Message("invalid k8s secret data".to_string())
                    })?;
                    let decoded = base64::engine::general_purpose::STANDARD
                        .decode(encoded)
                        .map_err(|e| VaultError::Message(e.to_string()))?;
                    secret_data.insert(key.clone(), decoded);
                }
            }
            if let Some(Value::Object(string_data)) = root_obj.get("stringData") {
                for (key, value) in string_data {
                    let text = value.as_str().ok_or_else(|| {
                        VaultError::Message("invalid k8s secret stringData".to_string())
                    })?;
                    secret_data.insert(key.clone(), text.as_bytes().to_vec());
                }
            }
            if !secret_data.is_empty() {
                for (key, value) in secret_data {
                    self.put_without_commit(&key, &value, true)?;
                }
                self.vault_type = root_obj
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
            }
        }
        if !name.is_empty() {
            self.set_name(name);
        }
        if self.name().is_empty() {
            return Err(VaultError::K8sNameRequired);
        }
        if !namespace.is_empty() {
            self.set_namespace(namespace);
        }
        if !secret_type.is_empty() {
            self.vault_type = secret_type.to_string();
        }
        self.commit()
    }

    fn get_data_ref(&self, secret_name: &str) -> String {
        format!("{{{{SLV.{}.{}}}}}", self.name(), secret_name)
    }

    fn get_unused_name(&self, name: &str) -> String {
        let mut name_to_use = name.to_string();
        let mut i = 1;
        while self.item_exists(&name_to_use) {
            name_to_use = format!("{name}_{i}");
            i += 1;
        }
        name_to_use
    }

    fn ref_blob(
        &mut self,
        data: &[u8],
        secret_name: &str,
        force_update: bool,
        encrypt: bool,
    ) -> (String, bool, Result<(), VaultError>) {
        if !secret_name_regex().is_match(secret_name) {
            return (String::new(), false, Err(VaultError::InvalidItemName));
        }
        if !force_update && self.item_exists(secret_name) {
            return (String::new(), true, Err(VaultError::ItemExistsAlready));
        }
        let result = self.get_data_ref(secret_name);
        let error = self.put_without_commit(secret_name, data, encrypt);
        (result, false, error)
    }

    fn yaml_traverse_and_update_ref_secrets(
        &mut self,
        value: &mut Value,
        path: &mut Vec<String>,
        force_update: bool,
        encrypt: bool,
    ) -> Result<bool, VaultError> {
        match value {
            Value::Object(map) => {
                let keys: Vec<String> = map.keys().cloned().collect();
                let mut updated = false;
                for key in keys {
                    path.push(key.clone());
                    let child = map.get_mut(&key).expect("key exists");
                    let value_updated = self.yaml_traverse_and_update_ref_secrets(
                        child,
                        path,
                        force_update,
                        encrypt,
                    )?;
                    path.pop();
                    updated = updated || value_updated;
                }
                Ok(updated)
            }
            Value::Array(items) => {
                let mut updated = false;
                for (index, item) in items.iter_mut().enumerate() {
                    path.push(index.to_string());
                    let value_updated = self.yaml_traverse_and_update_ref_secrets(
                        item,
                        path,
                        force_update,
                        encrypt,
                    )?;
                    path.pop();
                    updated = updated || value_updated;
                }
                Ok(updated)
            }
            Value::String(secret_value) => {
                if !secret_ref_regex().is_match(secret_value) {
                    let simplified = unsupported_secret_name_char_regex()
                        .replace_all(&path.join("__"), "_")
                        .into_owned();
                    let name = if !force_update {
                        self.get_unused_name(&simplified)
                    } else {
                        simplified
                    };
                    self.put_without_commit(&name, secret_value.as_bytes(), encrypt)?;
                    *secret_value = self.get_data_ref(&name);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            _ => Ok(false),
        }
    }

    fn yaml_json_ref(
        &mut self,
        data: &[u8],
        prefix_or_name: &str,
        force_update: bool,
        encrypt: bool,
        to_json: bool,
    ) -> (String, bool, bool, Result<(), VaultError>) {
        let mut unmarshaled = match commons::parse_yaml_value(data) {
            Ok(value) => value,
            Err(error) => return (String::new(), false, false, Err(VaultError::Message(error))),
        };
        let mut path = Vec::new();
        if !prefix_or_name.is_empty() {
            path.push(prefix_or_name.to_string());
        }
        let traverse_result = self.yaml_traverse_and_update_ref_secrets(
            &mut unmarshaled,
            &mut path,
            force_update,
            encrypt,
        );
        match traverse_result {
            Err(error) => {
                let conflicting = matches!(error, VaultError::ItemExistsAlready);
                (String::new(), conflicting, false, Err(error))
            }
            Ok(updated) => {
                let rendered = if to_json {
                    commons::go_json_marshal_string(&unmarshaled).map_err(VaultError::Message)
                } else {
                    commons::marshal_yaml_value(&unmarshaled).map_err(VaultError::Message)
                };
                match rendered {
                    Ok(result) => (result, false, updated, Ok(())),
                    Err(error) => (String::new(), false, false, Err(error)),
                }
            }
        }
    }

    /// Returns `(result_content, conflicting, error)` mirroring Go's `Vault.Ref`.
    pub fn ref_file(
        &mut self,
        ref_type: &str,
        file: &str,
        name: &str,
        force_update: bool,
        encrypt: bool,
        dry_run: bool,
    ) -> (String, bool, Result<(), VaultError>) {
        if !self.spec.writable {
            return (String::new(), false, Err(VaultError::NotWritable));
        }
        let data = match fs::read(file) {
            Ok(data) => data,
            Err(error) => {
                return (
                    String::new(),
                    false,
                    Err(VaultError::Message(error.to_string())),
                );
            }
        };
        let (result, conflicting, updated, mut error) = match ref_type {
            "yaml" | "yml" => self.yaml_json_ref(&data, name, force_update, encrypt, false),
            "json" => self.yaml_json_ref(&data, name, force_update, encrypt, true),
            _ => {
                let (r, c, e) = self.ref_blob(&data, name, force_update, encrypt);
                (r, c, true, e)
            }
        };
        if error.is_ok() && !conflicting && !dry_run && updated {
            if let Err(commit_error) = self.commit() {
                error = Err(commit_error);
            } else if let Err(write_error) = fs::write(file, result.as_bytes()) {
                error = Err(VaultError::Message(write_error.to_string()));
            }
        }
        if let Err(reload_error) = self.reload() {
            error = Err(reload_error);
        }
        (result, conflicting, error)
    }

    fn get_data_by_reference(&self, secret_ref: &str) -> Result<Vec<u8>, VaultError> {
        let separator = format!(".{}.", self.name());
        let sliced: Vec<&str> = secret_ref.split(&separator).collect();
        if sliced.len() != 2 {
            return Err(VaultError::InvalidReferenceFormat);
        }
        let secret_name = sliced[1].trim_matches(|c| c == ' ' || c == '}');
        self.get(secret_name)?.value()
    }

    fn deref_content(&self, content: &str) -> Result<Vec<u8>, VaultError> {
        let pattern = format!(
            r"\{{\{{\s*(SLV|slv)\.{}\.{}\s*\}}\}}",
            regex::escape(&self.name()),
            SECRET_NAME_PATTERN
        );
        let regex = Regex::new(&pattern).expect("valid vault ref regex");
        let refs: Vec<String> = regex
            .find_iter(content)
            .map(|m| m.as_str().to_string())
            .collect();
        if refs.len() == 1 && content.len() == refs[0].len() {
            return self.get_data_by_reference(&refs[0]);
        }
        let mut out = content.as_bytes().to_vec();
        for secret_ref in refs {
            let decrypted = self.get_data_by_reference(&secret_ref)?;
            out = replace_bytes(&out, secret_ref.as_bytes(), &decrypted);
        }
        Ok(out)
    }

    pub fn deref(&self, file: &str, preview_only_mode: bool) -> Result<String, VaultError> {
        if self.is_locked() {
            return Err(VaultError::Locked);
        }
        if !commons::file_exists(file) {
            return Err(VaultError::Message("file does not exist".to_string()));
        }
        let data = fs::read_to_string(file).map_err(|e| VaultError::Message(e.to_string()))?;
        let derefed = self.deref_content(&data)?;
        if preview_only_mode {
            return Ok(String::from_utf8_lossy(&derefed).into_owned());
        }
        fs::write(file, derefed).map_err(|e| VaultError::Message(e.to_string()))?;
        Ok(String::new())
    }
}

fn replace_bytes(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    if needle.is_empty() {
        return haystack.to_vec();
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut index = 0;
    while index < haystack.len() {
        if haystack[index..].starts_with(needle) {
            out.extend_from_slice(replacement);
            index += needle.len();
        } else {
            out.push(haystack[index]);
            index += 1;
        }
    }
    out
}

/// Package-level `Get` mirroring Go `vaults.Get` (file path or URL).
pub fn get_vault(vault_file_or_url: &str) -> Result<Vault, VaultError> {
    Vault::open(vault_file_or_url)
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

fn parse_import_map(import_data: &[u8]) -> Result<BTreeMap<String, String>, VaultError> {
    let value = commons::parse_yaml_value(import_data).map_err(VaultError::Message)?;
    let obj = value
        .as_object()
        .ok_or(VaultError::InvalidImportDataFormat)?;
    let mut out = BTreeMap::new();
    for (key, value) in obj {
        let text = value
            .as_str()
            .map(str::to_string)
            .or_else(|| match value {
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                _ => None,
            })
            .ok_or(VaultError::InvalidImportDataFormat)?;
        out.insert(key.clone(), text);
    }
    Ok(out)
}

/// Minimal `.env` parser compatible with `godotenv` for common files.
fn parse_dotenv(data: &[u8]) -> Result<BTreeMap<String, String>, VaultError> {
    let text = String::from_utf8_lossy(data);
    let mut out = BTreeMap::new();
    for raw_line in text.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("export ") {
            line = rest.trim_start();
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(VaultError::InvalidImportDataFormat);
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(VaultError::InvalidImportDataFormat);
        }
        let mut value = value.trim().to_string();
        if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            value = value[1..value.len() - 1]
                .replace("\\n", "\n")
                .replace("\\r", "\r")
                .replace("\\t", "\t")
                .replace("\\\"", "\"")
                .replace("\\\\", "\\");
        } else if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
            value = value[1..value.len() - 1].to_string();
        } else if let Some((unquoted, _)) = value.split_once(" #") {
            value = unquoted.trim_end().to_string();
        }
        out.insert(key.to_string(), value);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_go_vault_fixtures_is_byte_identical() {
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/parity/fixtures/corpus/vaults");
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
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/parity/fixtures/corpus/vaults");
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
}
