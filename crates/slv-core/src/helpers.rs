//! Vault helpers shared by CLI/API/TUI.

use crate::environments::Environment;
use crate::profiles;
use crate::vaults::Vault;
use base64::Engine;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs::{self, DirEntry};
use std::io;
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

fn read_sorted(dir: &Path) -> io::Result<Vec<DirEntry>> {
    let mut entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(DirEntry::file_name);
    Ok(entries)
}

/// True for a folder itself, but not for a link to one, because links can lead around in circles.
fn is_folder(entry: &DirEntry) -> bool {
    entry.file_type().is_ok_and(|kind| kind.is_dir())
}

fn is_vault(entry: &DirEntry) -> bool {
    is_vault_file_name(&entry.file_name().to_string_lossy()) && !entry.path().is_dir()
}

/// Lists the vaults in a folder, and with `recursive` also those in all folders below it. The
/// current folder is used if none is given.
pub fn list_vault_files(dir: &str, recursive: bool) -> Result<Vec<String>, String> {
    let base = match dir {
        "" => std::env::current_dir().map_err(|error| error.to_string())?,
        dir => PathBuf::from(dir),
    };
    let entries = read_sorted(&base).map_err(|error| error.to_string())?;
    let mut found = Vec::new();
    collect(entries, Path::new(""), recursive, &mut found);
    Ok(found)
}

fn collect(entries: Vec<DirEntry>, below: &Path, recursive: bool, found: &mut Vec<String>) {
    for entry in entries {
        let path = below.join(entry.file_name());
        if is_folder(&entry) {
            // A folder that this user can't read is no reason to leave out all the others.
            if recursive && let Ok(entries) = read_sorted(&entry.path()) {
                collect(entries, &path, recursive, found);
            }
        } else if is_vault(&entry) {
            found.push(path.to_string_lossy().into_owned());
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The names have slashes on every system, to compare them.
    fn with_slashes(files: Vec<String>) -> Vec<String> {
        let files = files.into_iter().map(|file| file.replace('\\', "/"));
        files.collect()
    }

    fn folder_with(files: &[&str]) -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        for file in files {
            let path = temp.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        temp
    }

    #[test]
    fn vaults_are_found_by_their_name() {
        let temp = folder_with(&[
            "b.slv.yaml",
            "a/deep/x.slv.yml",
            "c.slv",
            "a/z.slv.yaml",
            "values.yaml",
            "folder.slv/no.txt",
        ]);
        let list = |recursive| {
            with_slashes(list_vault_files(temp.path().to_str().unwrap(), recursive).unwrap())
        };
        assert_eq!(list(false), ["b.slv.yaml", "c.slv"]);
        assert_eq!(
            list(true),
            ["a/deep/x.slv.yml", "a/z.slv.yaml", "b.slv.yaml", "c.slv"]
        );
        assert!(list_vault_files("/does/not/exist", true).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn links_and_locked_folders_are_no_problem() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = folder_with(&["app/a.slv.yaml", "locked/l.slv.yaml", "z.slv.yaml"]);
        let base = temp.path();
        // Two links that lead back would be over a million million ways to the same file.
        symlink("..", base.join("app/up")).unwrap();
        symlink(".", base.join("app/here")).unwrap();
        symlink("a.slv.yaml", base.join("app/link.slv.yaml")).unwrap();
        symlink("app", base.join("folder.slv.yaml")).unwrap();
        let set_mode = |mode| {
            let mode = fs::Permissions::from_mode(mode);
            fs::set_permissions(base.join("locked"), mode).unwrap();
        };
        set_mode(0o000);
        // The administrator may read everything.
        let is_locked = fs::read_dir(base.join("locked")).is_err();
        let mut expected = vec!["app/a.slv.yaml", "app/link.slv.yaml", "z.slv.yaml"];
        if !is_locked {
            expected.insert(2, "locked/l.slv.yaml");
        }
        let listed = list_vault_files(base.to_str().unwrap(), true).unwrap();
        set_mode(0o700);
        assert_eq!(listed, expected);
    }
}
