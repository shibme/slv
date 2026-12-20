//! Vault helpers shared by CLI/API/TUI.

use crate::environments::Environment;
use crate::profiles;
use crate::vaults::Vault;
use base64::Engine;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const VAULT_FILE_NAME_EXT: &str = "slv";

#[derive(Debug, Clone, Serialize)]
pub struct VaultInfo {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(rename = "publicKey", skip_serializing_if = "String::is_empty")]
    pub public_key: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub accessors: BTreeMap<String, VaultAccessorInfo>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub items: BTreeMap<String, VaultItemInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultAccessorInfo {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub r#ref: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultItemInfo {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub plaintext: bool,
    #[serde(rename = "encryptedAt", skip_serializing_if = "String::is_empty")]
    pub encrypted_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hash: String,
}

fn is_vault_file_name(name: &str) -> bool {
    name.ends_with(&format!(".{VAULT_FILE_NAME_EXT}"))
        || name.ends_with(".slv.yaml")
        || name.ends_with(".slv.yml")
}

/// List vault files in a directory, matching Go `helpers.ListVaultFiles`.
pub fn list_vault_files(dir: &str, recursive: bool) -> Result<Vec<String>, String> {
    let base = if dir.is_empty() {
        std::env::current_dir().map_err(|e| e.to_string())?
    } else {
        PathBuf::from(dir)
    };
    let mut vault_files = Vec::new();
    if recursive {
        collect_recursive(&base, &base, &mut vault_files)?;
    } else {
        let mut entries: Vec<_> = fs::read_dir(&base)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_vault_file_name(&name) {
                vault_files.push(name);
            }
        }
    }
    Ok(vault_files)
}

fn collect_recursive(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_recursive(base, &path, out)?;
        } else {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_vault_file_name(&name) {
                match path.strip_prefix(base) {
                    Ok(rel) => out.push(rel.to_string_lossy().into_owned()),
                    Err(_) => out.push(path.to_string_lossy().into_owned()),
                }
            }
        }
    }
    Ok(())
}

/// Go `helpers.GetVaultInfo`.
pub fn get_vault_info(
    vault: &Vault,
    include_accessors: bool,
    encode_values_to_base64: bool,
) -> Option<VaultInfo> {
    let mut info = VaultInfo {
        name: vault.name(),
        public_key: vault.spec.config.public_key.clone(),
        locked: vault.is_locked(),
        accessors: BTreeMap::new(),
        items: BTreeMap::new(),
    };
    if include_accessors {
        let self_env = Environment::get_self();
        let profile = profiles::get_active_profile().ok();
        let root = profile
            .as_ref()
            .and_then(|profile| profile.get_root().ok().flatten());
        let accessors = vault.list_accessors().ok()?;
        for accessor in accessors {
            let accessor_pub_key = accessor.to_slv_string().ok()?;
            let accessor_info = if let Some(root) = &root {
                if root.public_key == accessor_pub_key {
                    Some(VaultAccessorInfo {
                        name: root.name.clone(),
                        email: root.email.clone(),
                        tags: root.tags.clone(),
                        r#ref: format!(
                            "Root (from {})",
                            profile.as_ref().map(profiles::Profile::name).unwrap_or("")
                        ),
                    })
                } else {
                    None
                }
            } else {
                None
            }
            .or_else(|| {
                if let Some(self_env) = &self_env
                    && self_env.public_key == accessor_pub_key
                {
                    return Some(VaultAccessorInfo {
                        name: self_env.name.clone(),
                        email: self_env.email.clone(),
                        tags: self_env.tags.clone(),
                        r#ref: "Self (Current User)".to_string(),
                    });
                }
                None
            })
            .or_else(|| {
                if let Some(profile) = &profile
                    && let Ok(Some(env)) = profile.get_env(&accessor_pub_key)
                {
                    let prefix = if env.env_type == "user" {
                        "User"
                    } else {
                        "Service"
                    };
                    return Some(VaultAccessorInfo {
                        name: env.name.clone(),
                        email: env.email.clone(),
                        tags: env.tags.clone(),
                        r#ref: format!("{prefix} (from {})", profile.name()),
                    });
                }
                None
            })
            .unwrap_or_else(|| VaultAccessorInfo {
                name: accessor_pub_key.clone(),
                email: String::new(),
                tags: Vec::new(),
                r#ref: "Unknown Accessor".to_string(),
            });
            info.accessors.insert(accessor_pub_key, accessor_info);
        }
    }
    let items = vault.get_all_items().ok()?;
    for (item_name, item) in items {
        let mut item_info = VaultItemInfo {
            value: String::new(),
            plaintext: item.is_plaintext(),
            encrypted_at: String::new(),
            hash: item.hash(),
        };
        if !item.is_plaintext()
            && let Some(encrypted_at) = item.encrypted_at()
        {
            item_info.encrypted_at = encrypted_at.to_rfc3339();
        }
        if item.is_plaintext() || !vault.is_locked() {
            let item_value = item.value().ok()?;
            item_info.value = if encode_values_to_base64 {
                base64::engine::general_purpose::STANDARD.encode(item_value)
            } else {
                String::from_utf8_lossy(&item_value).into_owned()
            };
        } else {
            item_info.value = "(Locked)".to_string();
        }
        info.items.insert(item_name, item_info);
    }
    Some(info)
}
