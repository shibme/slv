//! Environment model, definition strings, manifests, and self environment.

use crate::commons;
use crate::config;
use crate::crypto::{self, KeyType, PublicKey, SecretKey};
use crate::envproviders;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

pub const ENV_DEF_STRING_ABBREV: &str = "EDS";
pub const ENVIRONMENT_KEY_TYPE: KeyType = KeyType::Environment;
pub const SLV_PREFIX: &str = config::APP_NAME_UPPERCASE;
pub const USER: &str = "user";
pub const SERVICE: &str = "service";
pub const SELF_ENV_FILE_NAME: &str = ".self";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum EnvironmentError {
    #[error("this is not the definition of an environment, which starts with SLV_EDS_")]
    InvalidEnvDef,
    #[error("there is no such type of environment")]
    InvalidEnvironmentType,
    #[error("the environment has no public key")]
    PublicKeyNotFound,
    #[error("the list of environments exists already")]
    ManifestPathExistsAlready,
    #[error("there is no list of environments")]
    ManifestNotFound,
    #[error("the list of environments can't be written")]
    WritingManifest,
    #[error("the profile has a root environment already")]
    RootExistsAlready,
    #[error("the environment has no secret binding, so it can't be used on this computer")]
    MarkingSelfBindingNotFound,
    #[error("only the environment of a person can be used on this computer")]
    MarkingSelfNonUserEnv,
    #[error("the environment is not in the profile")]
    EnvNotFound,
    #[error("{0}")]
    Message(String),
}

impl From<crypto::CryptoError> for EnvironmentError {
    fn from(error: crypto::CryptoError) -> Self {
        EnvironmentError::Message(error.to_string())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Environment {
    #[serde(
        rename = "publicKey",
        skip_serializing_if = "String::is_empty",
        default
    )]
    pub public_key: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub email: String,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty", default)]
    pub env_type: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub binding: String,
}

pub fn is_valid_env_type(env_type: &str) -> bool {
    env_type == SERVICE || env_type == USER
}

impl Environment {
    pub fn new(
        name: &str,
        env_type: &str,
        pq: bool,
    ) -> Result<(Self, SecretKey), EnvironmentError> {
        if !is_valid_env_type(env_type) {
            return Err(EnvironmentError::InvalidEnvironmentType);
        }
        let mut secret_key = SecretKey::new(ENVIRONMENT_KEY_TYPE)?;
        let public_key = secret_key.public_key(pq)?;
        let public_key_str = public_key.to_slv_string()?;
        Ok((
            Environment {
                public_key: public_key_str,
                name: name.to_string(),
                email: String::new(),
                env_type: env_type.to_string(),
                tags: Vec::new(),
                binding: String::new(),
            },
            secret_key,
        ))
    }

    pub fn get_public_key(&self) -> Result<PublicKey, EnvironmentError> {
        if self.public_key.is_empty() {
            return Err(EnvironmentError::PublicKeyNotFound);
        }
        PublicKey::from_string(&self.public_key).map_err(Into::into)
    }

    pub fn set_email(&mut self, email: &str) {
        self.email = email.to_string();
    }

    pub fn add_tags(&mut self, tags: &[String]) {
        let tags = tags.iter().map(|tag| tag.trim().to_string());
        self.tags.extend(tags.filter(|tag| !tag.is_empty()));
    }

    pub fn from_def_str(env_def: &str) -> Result<Self, EnvironmentError> {
        let sliced: Vec<&str> = env_def.split('_').collect();
        if sliced.len() != 3 || sliced[0] != SLV_PREFIX || sliced[1] != ENV_DEF_STRING_ABBREV {
            return Err(EnvironmentError::InvalidEnvDef);
        }
        commons::deserialize(sliced[2]).map_err(EnvironmentError::Message)
    }

    pub fn to_def_str(&self, omit_secret_binding: bool) -> Result<String, String> {
        let mut copy = self.clone();
        if omit_secret_binding {
            copy.binding.clear();
        }
        let data = commons::serialize(&copy)?;
        Ok(format!("{SLV_PREFIX}_{ENV_DEF_STRING_ABBREV}_{data}"))
    }

    pub fn search(&self, query: &str) -> bool {
        self.search_text().contains(&query.to_lowercase())
    }

    /// Everything that a search looks at, in lower case. Whoever has many searches needs it only once.
    pub fn search_text(&self) -> String {
        let tags = self.tags.join("\n");
        let text = [&self.name, &self.email, &self.env_type, &tags].map(String::as_str);
        text.join("\n").to_lowercase()
    }

    pub fn get_self() -> Option<Self> {
        let path = config::get_app_data_dir().ok()?.join(SELF_ENV_FILE_NAME);
        commons::read_from_yaml::<Self>(&path).ok()
    }

    pub fn set_as_self(&self) -> Result<(), EnvironmentError> {
        if self.binding.is_empty() {
            return Err(EnvironmentError::MarkingSelfBindingNotFound);
        }
        if self.env_type != USER {
            return Err(EnvironmentError::MarkingSelfNonUserEnv);
        }
        let dir = config::get_app_data_dir().map_err(EnvironmentError::Message)?;
        commons::create_private_dir(&dir).map_err(|error| {
            let dir = dir.display();
            EnvironmentError::Message(format!("SLV can't store anything in {dir}: {error}"))
        })?;
        let path = dir.join(SELF_ENV_FILE_NAME);
        let value =
            serde_json::to_value(self).map_err(|e| EnvironmentError::Message(e.to_string()))?;
        commons::write_private_yaml(&path, &value).map_err(EnvironmentError::Message)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EnvManifest {
    #[serde(skip)]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub root: Option<Environment>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub environments: BTreeMap<String, Environment>,
}

impl EnvManifest {
    pub fn new_manifest(path: &str) -> Result<Self, EnvironmentError> {
        if commons::file_exists(path) {
            return Err(EnvironmentError::ManifestPathExistsAlready);
        }
        Ok(Self {
            path: Some(path.to_string()),
            root: None,
            environments: BTreeMap::new(),
        })
    }

    pub fn get_manifest(path: &str) -> Result<Self, EnvironmentError> {
        if !commons::file_exists(path) {
            return Err(EnvironmentError::ManifestNotFound);
        }
        let mut manifest: Self =
            commons::read_from_yaml(path).map_err(EnvironmentError::Message)?;
        manifest.path = Some(path.to_string());
        Ok(manifest)
    }

    fn write(&self) -> Result<(), EnvironmentError> {
        let Some(path) = &self.path else {
            return Err(EnvironmentError::WritingManifest);
        };
        let value = serde_json::to_value(self).map_err(|_| EnvironmentError::WritingManifest)?;
        commons::write_to_yaml(path, &value).map_err(|_| EnvironmentError::WritingManifest)
    }

    pub fn get_root(&self) -> Option<&Environment> {
        self.root.as_ref()
    }

    pub fn set_root(&mut self, env: Environment) -> Result<(), EnvironmentError> {
        if self.root.is_some() {
            return Err(EnvironmentError::RootExistsAlready);
        }
        self.root = Some(envproviders::shareable(env));
        self.write()
    }

    pub fn list_envs(&self) -> Vec<&Environment> {
        self.environments.values().collect()
    }

    pub fn get_env(&self, id: &str) -> Option<&Environment> {
        self.environments.get(id)
    }

    fn search_envs_query(&self, query: &str) -> Vec<&Environment> {
        let query = query.to_lowercase();
        self.environments
            .values()
            .filter(|env| env.search(&query))
            .collect()
    }

    pub fn search_envs(&self, queries: &[&str]) -> Vec<&Environment> {
        let mut out = Vec::new();
        for query in queries {
            if !query.is_empty() {
                out.extend(self.search_envs_query(query));
            }
        }
        out
    }

    pub fn delete_env(&mut self, id: &str) -> Result<Environment, EnvironmentError> {
        let env = self
            .environments
            .remove(id)
            .ok_or(EnvironmentError::EnvNotFound)?;
        self.write()?;
        Ok(env)
    }

    pub fn put_env(&mut self, env: Environment) -> Result<(), EnvironmentError> {
        if env.public_key.is_empty() {
            return Err(EnvironmentError::Message(
                EnvironmentError::PublicKeyNotFound.to_string(),
            ));
        }
        let env = envproviders::shareable(env);
        self.environments.insert(env.public_key.clone(), env);
        self.write()
    }
}
