//! Profile settings manifest.

use crate::commons;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(skip)]
    path: Option<String>,
    #[serde(rename = "allowChanges", default)]
    pub allow_changes: bool,
    #[serde(rename = "allowCreateEnv", default)]
    pub allow_create_env: bool,
    #[serde(rename = "allowCreateGroup", default)]
    pub allow_create_group: bool,
    #[serde(rename = "syncInterval", default)]
    pub sync_interval: i64,
    #[serde(rename = "allowGroups", default)]
    pub allow_groups: bool,
    #[serde(rename = "allowVaultSharing", default)]
    pub allow_vault_sharing: bool,
}

impl Settings {
    pub fn new_manifest(path: &str) -> Result<Self, String> {
        if commons::file_exists(path) {
            return Err("manifest path exists already".to_string());
        }
        Ok(Self {
            path: Some(path.to_string()),
            ..Default::default()
        })
    }

    pub fn get_manifest(path: &str) -> Result<Self, String> {
        if !commons::file_exists(path) {
            return Err("manifest not found".to_string());
        }
        let mut settings: Self = commons::read_from_yaml(path)?;
        settings.path = Some(path.to_string());
        Ok(settings)
    }
}
