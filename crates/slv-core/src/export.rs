//! The values of a vault in the formats that scripts read, and as the environment of a command.

use crate::commons;
use crate::vaults::{Vault, VaultError, VaultItem};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Local, SecondsFormat, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;

/// These open a vault, so no other program gets them.
const OWN_SECRETS_PREFIX: &str = "SLV_ENV_SECRET_";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    Yaml,
    Envar,
}

impl Format {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_lowercase().as_str() {
            "json" => Self::Json,
            "yaml" | "yml" => Self::Yaml,
            "envar" | "envars" | "env" | ".env" => Self::Envar,
            _ => return None,
        })
    }
}

pub struct Entry {
    pub name: String,
    pub value: Vec<u8>,
    pub is_plaintext: bool,
    encrypted_at: Option<DateTime<Utc>>,
    hash: String,
}

impl Entry {
    pub fn new(name: &str, item: &VaultItem) -> Result<Self, VaultError> {
        Ok(Self {
            name: name.to_string(),
            value: item.value()?,
            is_plaintext: item.is_plaintext(),
            encrypted_at: item.encrypted_at(),
            hash: item.hash(),
        })
    }
}

#[derive(Serialize)]
struct Details {
    #[serde(skip_serializing_if = "String::is_empty")]
    value: String,
    #[serde(rename = "isPlaintext", skip_serializing_if = "std::ops::Not::not")]
    is_plaintext: bool,
    #[serde(rename = "encryptedAt", skip_serializing_if = "String::is_empty")]
    encrypted_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    hash: String,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Shown {
    Value(String),
    Details(Details),
}

/// Lines like `NAME="value"` and YAML have every byte of a value. JSON only knows text.
pub fn export(format: Format, entries: &[Entry], with_details: bool) -> Result<Vec<u8>, String> {
    if format == Format::Envar {
        let mut lines = Vec::new();
        for entry in entries {
            lines.extend_from_slice(format!("{}=\"", entry.name).as_bytes());
            for &byte in &entry.value {
                if matches!(byte, b'\\' | b'"') {
                    lines.push(b'\\');
                }
                lines.push(byte);
            }
            lines.extend_from_slice(b"\"\n");
        }
        return Ok(lines);
    }
    let mut values = BTreeMap::new();
    let mut binary = BTreeSet::new();
    for entry in entries {
        let value = match std::str::from_utf8(&entry.value) {
            Ok(text) => text.to_string(),
            Err(_) if format == Format::Yaml => {
                binary.insert(&entry.name);
                STANDARD.encode(&entry.value)
            }
            Err(_) => String::from_utf8_lossy(&entry.value).into_owned(),
        };
        let shown = if with_details {
            let time = entry.encrypted_at.map(|time| time.with_timezone(&Local));
            let time = time.map(|time| time.to_rfc3339_opts(SecondsFormat::Secs, true));
            Shown::Details(Details {
                value,
                is_plaintext: entry.is_plaintext,
                encrypted_at: time.unwrap_or_default(),
                hash: entry.hash.clone(),
            })
        } else {
            Shown::Value(value)
        };
        values.insert(&entry.name, shown);
    }
    let text = match format {
        Format::Json => commons::to_pretty_json(&values)?,
        _ if !binary.is_empty() => to_yaml_with_bytes(&values, &binary)?,
        _ => {
            let values = serde_json::to_value(&values).map_err(|error| error.to_string())?;
            commons::marshal_yaml_value(&values)?
        }
    };
    Ok(text.into_bytes())
}

/// The values in `binary` are Base64 already, and get the tag that tells it to other programs.
fn to_yaml_with_bytes(
    values: &BTreeMap<&String, Shown>,
    binary: &BTreeSet<&String>,
) -> Result<String, String> {
    let mut names: Vec<_> = values.keys().collect();
    names.sort_by(|a, b| commons::natural_cmp(a, b));
    let mut text = String::new();
    for name in names {
        let entry = serde_json::json!({ name.as_str(): values[name] });
        let mut lines = commons::marshal_yaml_value(&entry)?;
        if binary.contains(name) {
            // The value is the last part of an entry, and Base64 has no colon.
            let start = lines.rfind(": ").map_or(0, |colon| colon + 2);
            lines.insert_str(start, "!!binary ");
        }
        text.push_str(&lines);
    }
    Ok(text)
}

/// The environment of a command: that of SLV itself, without the keys, and the values of a vault.
pub fn command_environment(
    vault: &Vault,
    prefix: &str,
) -> Result<Vec<(OsString, OsString)>, VaultError> {
    let is_own_secret = |name: &OsString| {
        let name = name.to_string_lossy().to_ascii_uppercase();
        name.starts_with(OWN_SECRETS_PREFIX)
    };
    let mut variables: Vec<_> = std::env::vars_os()
        .filter(|(name, _)| !is_own_secret(name))
        .collect();
    for (name, value) in vault.get_all_values()? {
        if value.contains(&0) {
            return Err(VaultError::Message(format!(
                "the value of {name} has a zero byte in it, which no environment variable can have"
            )));
        }
        variables.push((format!("{prefix}{name}").into(), os_string(value)));
    }
    Ok(variables)
}

#[cfg(unix)]
fn os_string(value: Vec<u8>) -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(value)
}

#[cfg(not(unix))]
fn os_string(value: Vec<u8>) -> OsString {
    String::from_utf8_lossy(&value).into_owned().into()
}
