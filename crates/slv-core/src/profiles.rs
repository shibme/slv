//! Profile manager and git/HTTP remotes.

use crate::commons;
use crate::config;
use crate::crypto::{PublicKey, shorten_key};
use crate::download;
use crate::environments::{EnvManifest, Environment, EnvironmentError};
use crate::git_profile;
use crate::history::{self, Names};
use crate::keystore;
use crate::notices;
use crate::settings::{Action, SETTINGS_FILE_NAMES, Settings};
use base64::Engine;
use chrono::{DateTime, Local, Utc};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, TryLockError};
use std::path::{Path, PathBuf};
use std::slice;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};
use thiserror::Error;

pub const PROFILES_DIR_NAME: &str = "profiles";
pub const PROFILE_MGR_CONFIG_FILE_NAME: &str = ".profiles.yaml";
pub const PROFILE_CONFIG_FILE_NAME: &str = ".profile.yaml";
pub const PROFILE_DATA_DIR_NAME: &str = "data";
pub const DEFAULT_SYNC_INTERVAL: Duration = Duration::from_secs(3600);
pub const DEFAULT_ENV_MANIFEST_FILE_NAME: &str = "environments.yaml";
pub const PROFILE_CRYPTO_KEY_NAME: &[u8] = b"slv_profiles";

pub const ENV_MANIFEST_FILE_NAMES: &[&str] = &[DEFAULT_ENV_MANIFEST_FILE_NAME, "environments.yml"];

const PROFILE_SETUP_LOCK_FILE_NAME: &str = ".setup.lock";
const PROFILE_UPDATE_LOCK_FILE_NAME: &str = ".update.lock";
const PATIENCE_WITH_HISTORY: Duration = Duration::from_secs(1);
/// How long SLV waits for another one that works with the same copy of a profile. Somebody may have
/// stopped that one with Ctrl+Z.
const PATIENCE_WITH_OTHERS: Duration = Duration::from_secs(30);
/// How old the list of a team may be when it decides who gets access. Whoever gives access to many
/// vaults in a row doesn't have to wait for the server every time.
const NEWEST: Duration = Duration::from_secs(60);
/// Nobody wants to read more of a name in the name of a branch.
const MAX_BRANCH_NAME: usize = 50;
const CONFIG_HTTP_URL_KEY: &str = "url";
const CONFIG_HTTP_HEADER_KEY: &str = "auth-header";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProfileError {
    #[error("the profile is not on this computer")]
    PathDoesNotExist,
    #[error("SLV can't make a folder for profiles")]
    CreatingProfilesHomeDir,
    #[error("SLV has no folder for profiles")]
    InitializingProfileManagementDir,
    #[error("SLV can't read its folder for profiles")]
    OpeningProfileManagementDir,
    #[error("there is no such profile")]
    ProfileNotFound,
    #[error("a profile with this name exists already")]
    ProfileExistsAlready,
    #[error(
        "invalid profile name: it can't be empty, `.` or `..`, or contain `/`, `\\`, `:` or control characters"
    )]
    InvalidProfileName,
    #[error("there is no active profile")]
    NoActiveProfileSet,
    #[error("the active profile can't be changed")]
    SettingActiveProfile,
    #[error("the active profile can't be removed")]
    DeletingActiveProfile,
    #[error("there is no such type of profile")]
    RemoteTypeDoesNotExist,
    #[error("the profile can only be read")]
    RemotePushNotSupported,
    #[error("the server has refused the change: {0}")]
    Refused(String),
    #[error("the server has refused the branch {0}: {1}")]
    RefusedBranch(String, String),
    #[error("{0}, and only its environments get access")]
    NotInTeam(String),
    #[error(
        "others on the way could read the credentials, because the connection has no encryption. Use https:// instead"
    )]
    ExposedCredentials,
    #[error("{0}")]
    Message(String),
}

#[derive(Clone, Debug)]
pub struct RemoteArg {
    pub name: &'static str,
    pub required: bool,
    pub sensitive: bool,
    pub description: &'static str,
}

const HTTP_ARGS: &[RemoteArg] = &[
    RemoteArg {
        name: CONFIG_HTTP_URL_KEY,
        required: true,
        sensitive: false,
        description: "The HTTP base URL of the remote profile",
    },
    RemoteArg {
        name: CONFIG_HTTP_HEADER_KEY,
        required: false,
        sensitive: true,
        description: "The header to be used as authentication for the HTTP URL. E.g. 'Authorization: Bearer <token>'",
    },
];

const GIT_ARGS: &[RemoteArg] = &[
    RemoteArg {
        name: "repo",
        required: true,
        sensitive: false,
        description: "Git repository URL of the remote profile",
    },
    RemoteArg {
        name: "branch",
        required: false,
        sensitive: false,
        description: "Git branch to be used for the remote profile",
    },
    RemoteArg {
        name: "committer-email",
        required: false,
        sensitive: false,
        description: "Email address to be used as the author of the commit",
    },
    RemoteArg {
        name: "committer-name",
        required: false,
        sensitive: false,
        description: "Name to be used as the author of the commit",
    },
    RemoteArg {
        name: "username",
        required: false,
        sensitive: true,
        description: "Username to authenticate with the git repository over HTTP",
    },
    RemoteArg {
        name: "token",
        required: false,
        sensitive: true,
        description: "Token to authenticate with the git repository over HTTP",
    },
    RemoteArg {
        name: "ssh-key",
        required: false,
        sensitive: true,
        description: "Path to the SSH private key file to authenticate with the git repository over SSH",
    },
];

pub fn list_remote_names() -> Vec<&'static str> {
    vec!["git", "http"]
}

pub fn get_remote_type_args(name: &str) -> &'static [RemoteArg] {
    match name {
        "git" => GIT_ARGS,
        "http" => HTTP_ARGS,
        _ => &[],
    }
}

/// A duration as it is written in the file of a profile: `1h0m0s`.
pub fn format_duration(duration: Duration) -> String {
    let total_nanos = duration.as_nanos();
    if total_nanos == 0 {
        return "0s".to_string();
    }
    let mut out = String::new();
    let mut remaining = total_nanos;
    let hours = remaining / 3_600_000_000_000;
    remaining %= 3_600_000_000_000;
    let minutes = remaining / 60_000_000_000;
    remaining %= 60_000_000_000;
    let seconds = remaining / 1_000_000_000;
    remaining %= 1_000_000_000;
    if hours > 0 {
        out.push_str(&format!("{hours}h"));
    }
    if minutes > 0 || hours > 0 {
        out.push_str(&format!("{minutes}m"));
    }
    if remaining == 0 {
        out.push_str(&format!("{seconds}s"));
    } else if seconds > 0 || hours > 0 || minutes > 0 {
        out.push_str(&format!("{seconds}.{remaining:09}s"));
    } else {
        out.push_str(&format!("{remaining}ns"));
    }
    out
}

/// Reads durations like `90s`, `30m` or `1h30m`.
pub fn parse_duration(value: &str) -> Result<Duration, String> {
    if value == "0" || value == "0s" {
        return Ok(Duration::ZERO);
    }
    let mut total = 0f64;
    let mut number = String::new();
    let mut unit = String::new();
    let chars = value.chars().peekable();
    for ch in chars {
        if ch.is_ascii_digit() || ch == '.' {
            if !unit.is_empty() {
                total += number
                    .parse::<f64>()
                    .map_err(|_| format!("invalid duration: {value}"))?
                    * unit_multiplier(&unit).ok_or_else(|| format!("invalid duration: {value}"))?;
                number.clear();
                unit.clear();
            }
            number.push(ch);
        } else {
            unit.push(ch);
        }
    }
    if !number.is_empty() {
        total += number
            .parse::<f64>()
            .map_err(|_| format!("invalid duration: {value}"))?
            * unit_multiplier(&unit).ok_or_else(|| format!("invalid duration: {value}"))?;
    }
    Duration::try_from_secs_f64(total).map_err(|_| format!("invalid duration: {value}"))
}

fn unit_multiplier(unit: &str) -> Option<f64> {
    Some(match unit {
        "ns" => 1e-9,
        "us" | "µs" => 1e-6,
        "ms" => 1e-3,
        "s" => 1.0,
        "m" => 60.0,
        "h" => 3600.0,
        _ => return None,
    })
}

#[derive(Clone, Debug)]
struct ProfileConfig {
    file: String,
    remote_type: String,
    read_only: bool,
    synced_at: DateTime<Utc>,
    sync_interval: Duration,
    config: BTreeMap<String, String>,
    decrypted: bool,
}

static PROFILE_CONFIG_CACHE: Mutex<BTreeMap<String, ProfileConfig>> = Mutex::new(BTreeMap::new());
static PROFILE_CRYPTO_KEY: Mutex<Option<xipher::SecretKey>> = Mutex::new(None);
static PROFILE_LOADED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// When it wasn't possible to update a profile.
static PROFILE_FAILURES: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());
static PROFILE_MANAGER_LIST: Mutex<Option<BTreeSet<String>>> = Mutex::new(None);

fn cache_profile_config(config: &ProfileConfig) {
    PROFILE_CONFIG_CACHE
        .lock()
        .expect("profile config cache lock")
        .insert(config.file.clone(), config.clone());
}

fn get_cached_profile_config(file: &str) -> Result<ProfileConfig, ProfileError> {
    if let Some(config) = PROFILE_CONFIG_CACHE
        .lock()
        .expect("profile config cache lock")
        .get(file)
        .cloned()
    {
        return Ok(config);
    }
    let config = ProfileConfig::load(file)?;
    cache_profile_config(&config);
    Ok(config)
}

fn invalidate_profile_cache(profile_dir: &Path, file: &str) {
    let key = profile_dir.to_string_lossy().into_owned();
    PROFILE_LOADED
        .lock()
        .expect("profile loaded cache lock")
        .remove(&key);
    PROFILE_CONFIG_CACHE
        .lock()
        .expect("profile config cache lock")
        .remove(file);
}

impl ProfileConfig {
    fn load(path: &str) -> Result<Self, ProfileError> {
        let root = commons::read_yaml_value(path).map_err(ProfileError::Message)?;
        let obj = root
            .as_object()
            .ok_or_else(|| ProfileError::Message("invalid profile config".to_string()))?;
        let remote_type = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let read_only = obj
            .get("readOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let synced_at_str = obj.get("syncedAt").and_then(Value::as_str).unwrap_or("");
        let synced_at = DateTime::parse_from_rfc3339(synced_at_str)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
        let interval_str = obj
            .get("syncInterval")
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string())
            })
            .unwrap_or_else(|| format_duration(DEFAULT_SYNC_INTERVAL));
        let sync_interval = parse_duration(&interval_str).unwrap_or(DEFAULT_SYNC_INTERVAL);
        let mut config = BTreeMap::new();
        if let Some(Value::Object(map)) = obj.get("config") {
            for (key, value) in map {
                if let Some(text) = value.as_str() {
                    config.insert(key.clone(), text.to_string());
                }
            }
        }
        Ok(Self {
            file: path.to_string(),
            remote_type,
            read_only,
            synced_at,
            sync_interval,
            config,
            decrypted: false,
        })
    }

    fn sensitive_arg_names(&self) -> Vec<&'static str> {
        get_remote_type_args(&self.remote_type)
            .iter()
            .filter(|arg| arg.sensitive)
            .map(|arg| arg.name)
            .collect()
    }

    fn has_sensitive_values(&self) -> bool {
        self.sensitive_arg_names().iter().any(|name| {
            self.config
                .get(*name)
                .is_some_and(|value| !value.is_empty())
        })
    }

    fn decrypt(&mut self) -> Result<(), ProfileError> {
        self.decrypt_with_key(None)
    }

    fn decrypt_with_key(
        &mut self,
        explicit_key: Option<&xipher::SecretKey>,
    ) -> Result<(), ProfileError> {
        if self.decrypted {
            return Ok(());
        }
        if !self.has_sensitive_values() {
            self.decrypted = true;
            return Ok(());
        }
        let owned_key;
        let sk = match explicit_key {
            Some(key) => key,
            None => {
                owned_key = get_crypto_key()?;
                &owned_key
            }
        };
        for arg in get_remote_type_args(&self.remote_type) {
            if !arg.sensitive {
                continue;
            }
            if let Some(value) = self.config.get(arg.name).cloned() {
                if value.is_empty() {
                    continue;
                }
                let ciphertext = base64::engine::general_purpose::STANDARD
                    .decode(&value)
                    .map_err(|e| ProfileError::Message(e.to_string()))?;
                let plain = sk
                    .decrypt(&ciphertext)
                    .map_err(|e| ProfileError::Message(e.to_string()))?;
                self.config.insert(
                    arg.name.to_string(),
                    String::from_utf8_lossy(&plain).into_owned(),
                );
            }
        }
        self.decrypted = true;
        Ok(())
    }

    fn write(&mut self) -> Result<(), ProfileError> {
        self.write_with_key(None)
    }

    fn write_with_key(
        &mut self,
        explicit_key: Option<&xipher::SecretKey>,
    ) -> Result<(), ProfileError> {
        self.synced_at = Utc::now();
        let mut plain_map = BTreeMap::new();
        if self.decrypted && self.has_sensitive_values() {
            let owned_key;
            let sk = match explicit_key {
                Some(key) => key,
                None => {
                    owned_key = get_crypto_key()?;
                    &owned_key
                }
            };
            for arg in get_remote_type_args(&self.remote_type) {
                if !arg.sensitive {
                    continue;
                }
                if let Some(value) = self.config.get(arg.name).cloned() {
                    if value.is_empty() {
                        continue;
                    }
                    plain_map.insert(arg.name.to_string(), value.clone());
                    let ciphertext = sk
                        .encrypt(value.as_bytes(), true, false)
                        .map_err(|e| ProfileError::Message(e.to_string()))?;
                    self.config.insert(
                        arg.name.to_string(),
                        base64::engine::general_purpose::STANDARD.encode(ciphertext),
                    );
                }
            }
        }
        let mut root = Map::new();
        root.insert("type".to_string(), Value::String(self.remote_type.clone()));
        root.insert("readOnly".to_string(), Value::Bool(self.read_only));
        root.insert(
            "syncedAt".to_string(),
            Value::String(
                self.synced_at
                    .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true),
            ),
        );
        root.insert(
            "syncInterval".to_string(),
            Value::String(format_duration(self.sync_interval)),
        );
        let mut config_map = Map::new();
        for (key, value) in &self.config {
            config_map.insert(key.clone(), Value::String(value.clone()));
        }
        root.insert("config".to_string(), Value::Object(config_map));
        let result = commons::write_private_yaml(&self.file, &Value::Object(root));
        let result = result.map_err(ProfileError::Message);
        for (key, value) in plain_map {
            self.config.insert(key, value);
        }
        if result.is_ok() {
            cache_profile_config(self);
        }
        result
    }
}

fn get_crypto_key() -> Result<xipher::SecretKey, ProfileError> {
    let mut cached = PROFILE_CRYPTO_KEY
        .lock()
        .expect("profile crypto key cache lock");
    if let Some(sk) = cached.as_ref() {
        return Ok(sk.clone());
    }
    let sk = match keystore::get(PROFILE_CRYPTO_KEY_NAME, true) {
        Ok(sk_bytes) => xipher::SecretKey::parse_secret_key(&sk_bytes).map_err(|e| {
            ProfileError::Message(format!("error creating secret key from bytes: {e}"))
        })?,
        Err(err) if err == keystore::ERR_NOT_FOUND => {
            let sk = xipher::SecretKey::new().map_err(|e| {
                ProfileError::Message(format!("error creating new secret key: {e}"))
            })?;
            let sk_bytes = sk.bytes().map_err(|e| {
                ProfileError::Message(format!("error getting secret key bytes: {e}"))
            })?;
            keystore::put(PROFILE_CRYPTO_KEY_NAME, &sk_bytes, true).map_err(|e| {
                ProfileError::Message(format!("error saving secret key to keystore: {e}"))
            })?;
            sk
        }
        Err(err) => {
            return Err(ProfileError::Message(format!(
                "error getting secret key from keystore: {err}"
            )));
        }
    };
    *cached = Some(sk.clone());
    Ok(sk)
}

fn compare_and_write_file(file_path: &Path, data: &[u8]) -> Result<(), String> {
    if commons::file_exists(file_path) {
        let content = fs::read(file_path).map_err(|e| format!("failed to read file: {e}"))?;
        if content == data {
            return Ok(());
        }
    }
    fs::write(file_path, data).map_err(|e| format!("failed to write file: {e}"))
}

/// Some servers show one instead of saying that a file doesn't exist, or that they want to know who
/// asks.
fn is_web_page(content: &[u8]) -> bool {
    content.trim_ascii_start().starts_with(b"<")
}

const WEB_PAGE: &str = "it is a web page, maybe because somebody has to sign in";

/// The answer of a server only replaces the copy of a profile if it can be read.
fn check_env_manifest(content: &[u8]) -> Result<(), String> {
    if is_web_page(content) {
        return Err(WEB_PAGE.to_string());
    }
    match commons::parse_yaml_value(content)? {
        Value::Object(_) | Value::Null => Ok(()),
        _ => Err("it is no list of environments".to_string()),
    }
}

fn http_pull(name: &str, dir: &str, cfg: &BTreeMap<String, String>) -> Result<(), String> {
    let url = cfg
        .get(CONFIG_HTTP_URL_KEY)
        .map(|s| s.trim_end_matches('/').to_string())
        .unwrap_or_default();
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(format!("invalid HTTP URL: {url}"));
    }
    let header = cfg.get(CONFIG_HTTP_HEADER_KEY);
    let credentials = match header.filter(|header| !header.is_empty()) {
        // It isn't part of the message, because it could be a secret.
        Some(header) => Some(header.split_once(':').ok_or(
            "invalid header format: a name, a colon and a value are necessary, like `Authorization: Bearer <token>`",
        )?),
        None => None,
    };
    let credentials = credentials.map(|(name, value)| (name.trim(), value.trim()));
    let mut environment_bytes = Vec::new();
    let mut env_manifest_file = String::new();
    for name in ENV_MANIFEST_FILE_NAMES {
        let bytes = download::get(&format!("{url}/{name}"), credentials)
            .map_err(|e| format!("the list of environments can't be downloaded: {e}"))?;
        if !bytes.is_empty() {
            check_env_manifest(&bytes).map_err(|error| {
                let server = download::server_of(&url);
                format!("failed to read {name} from {server}: {error}")
            })?;
            environment_bytes = bytes;
            env_manifest_file = (*name).to_string();
            break;
        }
    }
    fs::create_dir_all(dir).map_err(|e| format!("failed to create profile directory: {e}"))?;
    if !environment_bytes.is_empty() {
        compare_and_write_file(&Path::new(dir).join(&env_manifest_file), &environment_bytes)
            .map_err(|e| format!("failed to write environments manifest: {e}"))?;
    }
    // Not every team has rules. So a problem with them doesn't stop anybody.
    if let Err((has_copy, error)) = http_pull_settings(Path::new(dir), &url, credentials) {
        let file = SETTINGS_FILE_NAMES[0];
        let so = match has_copy {
            true => "the rules from before still apply",
            false => "SLV doesn't know the rules of the team",
        };
        notices::add(format!(
            "the file {file} of the profile {name} can't be updated, so {so}: {error}"
        ));
    }
    Ok(())
}

/// Gets the settings of a team, and removes the copy if there are none any more. An error comes with
/// whether there is still a copy.
fn http_pull_settings(
    dir: &Path,
    url: &str,
    credentials: Option<(&str, &str)>,
) -> Result<(), (bool, String)> {
    let files = SETTINGS_FILE_NAMES.map(|name| (name, dir.join(name)));
    let has_copy = files.iter().any(|(_, copy)| copy.exists());
    let mut newest = None;
    for (name, copy) in &files {
        match download::get(&format!("{url}/{name}"), credentials) {
            Ok(content) if content.is_empty() => {}
            // Without a copy, this only means that there is no such file.
            Ok(content) if is_web_page(&content) && !has_copy => {}
            Err(problem) if problem.is_refusal() && !has_copy => {}
            Ok(content) if is_web_page(&content) => return Err((has_copy, WEB_PAGE.to_string())),
            Err(problem) => return Err((has_copy, problem.to_string())),
            Ok(content) => {
                newest = Some((copy, content));
                break;
            }
        }
    }
    for (_, copy) in &files {
        if copy.exists() && newest.as_ref().is_none_or(|(newest, _)| *newest != copy) {
            fs::remove_file(copy).map_err(|error| (true, error.to_string()))?;
        }
    }
    match newest {
        Some((copy, content)) => {
            compare_and_write_file(copy, &content).map_err(|error| (has_copy, error))
        }
        None => Ok(()),
    }
}

fn http_setup(name: &str, dir: &str, cfg: &BTreeMap<String, String>) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("failed to create profile data directory: {e}"))?;
    if let Err(err) = http_pull(name, dir, cfg) {
        let _ = fs::remove_dir_all(dir);
        return Err(err);
    }
    Ok(())
}

/// Where a profile comes from, and whether credentials are sent there.
struct Remote<'a> {
    address: &'a str,
    has_credentials: bool,
}

impl<'a> Remote<'a> {
    fn new(remote_type: &str, config: &'a BTreeMap<String, String>) -> Self {
        let key = match remote_type {
            "http" => CONFIG_HTTP_URL_KEY,
            _ => "repo",
        };
        let address = config.get(key).map_or("", String::as_str);
        let is_set = |arg: &RemoteArg| config.get(arg.name).is_some_and(|v| !v.is_empty());
        let mut secrets = get_remote_type_args(remote_type)
            .iter()
            .filter(|arg| arg.sensitive);
        Self {
            address,
            has_credentials: secrets.any(is_set) || download::has_login(address),
        }
    }

    fn warn_if_exposed(&self, profile_name: &str) {
        if download::is_exposed(self.address) {
            let also = match self.has_credentials {
                true => ", and read its credentials",
                false => "",
            };
            notices::add(format!(
                "the profile {profile_name} comes from {} without encryption, so others on the way can change its environments{also}. Use https:// instead",
                download::server_of(self.address)
            ));
        }
    }
}

fn profiles_root() -> Result<PathBuf, ProfileError> {
    let dir = config::get_app_data_dir().map_err(ProfileError::Message)?;
    Ok(dir.join(PROFILES_DIR_NAME))
}

fn manager_config_path() -> Result<PathBuf, ProfileError> {
    Ok(profiles_root()?.join(PROFILE_MGR_CONFIG_FILE_NAME))
}

/// A profile is a folder below `profiles`, so its name has to be one plain part of a path, on
/// every system.
fn is_valid_profile_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && !name.contains(['/', '\\', ':'])
        && !name.contains(char::is_control)
}

/// The folder of a profile that exists. No other name may lead to a folder.
fn known_profile_dir(profile_name: &str) -> Result<PathBuf, ProfileError> {
    if !list()?.iter().any(|name| name == profile_name) {
        return Err(ProfileError::ProfileNotFound);
    }
    Ok(profiles_root()?.join(profile_name))
}

/// A lock ends with the process at the latest. Windows only locks a file that may be written, which is
/// more than the right to append to it.
fn open_lock(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::File::options();
    options.create(true).truncate(false).write(true).open(path)
}

/// Whoever makes a profile shares this lock. So nobody takes a folder for rubbish while it is made.
fn open_setup_lock(root: &Path) -> std::io::Result<fs::File> {
    open_lock(&root.join(PROFILE_SETUP_LOCK_FILE_NAME))
}

/// Removes what is left of a profile if its setup was interrupted, unless it is still going on.
fn remove_unfinished_profiles(root: &Path, dirs: &[PathBuf]) -> Result<(), ProfileError> {
    let lock = open_setup_lock(root);
    let in_use = |lock: &fs::File| matches!(lock.try_lock(), Err(TryLockError::WouldBlock));
    if lock.as_ref().is_ok_and(in_use) {
        return Ok(());
    }
    for dir in dirs {
        // It may have been finished in the meantime.
        if dir.is_dir() && !dir.join(PROFILE_CONFIG_FILE_NAME).is_file() {
            fs::remove_dir_all(dir).map_err(|e| {
                ProfileError::Message(format!("error removing invalid profile directory: {e}"))
            })?;
        }
    }
    Ok(())
}

fn init_profile_manager() -> Result<(), ProfileError> {
    let mut cached = PROFILE_MANAGER_LIST
        .lock()
        .expect("profile manager cache lock");
    if cached.is_some() {
        return Ok(());
    }
    let root = profiles_root()?;
    if !root.exists() {
        commons::create_private_dir(&root).map_err(|_| ProfileError::CreatingProfilesHomeDir)?;
    } else if !root.is_dir() {
        return Err(ProfileError::InitializingProfileManagementDir);
    }
    let entries = fs::read_dir(&root).map_err(|_| ProfileError::OpeningProfileManagementDir)?;
    let mut names = BTreeSet::new();
    let mut unfinished = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| ProfileError::OpeningProfileManagementDir)?;
        let path = entry.path();
        if path.is_dir() {
            if path.join(PROFILE_CONFIG_FILE_NAME).is_file() {
                if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                    names.insert(name.to_string());
                }
            } else {
                unfinished.push(path);
            }
        }
    }
    if !unfinished.is_empty() {
        remove_unfinished_profiles(&root, &unfinished)?;
    }
    let cfg_path = root.join(PROFILE_MGR_CONFIG_FILE_NAME);
    if !cfg_path.exists() {
        let mut root_obj = Map::new();
        root_obj.insert("active".to_string(), Value::String(String::new()));
        commons::write_private_yaml(&cfg_path, &Value::Object(root_obj)).map_err(|e| {
            ProfileError::Message(format!("error creating profile manager config file: {e}"))
        })?;
    }
    *cached = Some(names);
    Ok(())
}

fn read_active_profile_name() -> Result<String, ProfileError> {
    let path = manager_config_path()?;
    if !commons::file_exists(&path) {
        return Ok(String::new());
    }
    let root = commons::read_yaml_value(&path).map_err(|e| {
        ProfileError::Message(format!("error reading profile manager config file: {e}"))
    })?;
    Ok(root
        .get("active")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string())
}

fn write_active_profile_name(name: &str) -> Result<(), ProfileError> {
    let mut root = Map::new();
    root.insert("active".to_string(), Value::String(name.to_string()));
    commons::write_private_yaml(manager_config_path()?, &Value::Object(root))
        .map_err(|_| ProfileError::SettingActiveProfile)
}

pub fn list() -> Result<Vec<String>, ProfileError> {
    init_profile_manager()?;
    Ok(PROFILE_MANAGER_LIST
        .lock()
        .expect("profile manager cache lock")
        .as_ref()
        .map(|names| names.iter().cloned().collect())
        .unwrap_or_default())
}

pub struct Profile {
    name: String,
    dir: PathBuf,
    data_dir: PathBuf,
}

/// What is known about a profile without asking its server.
#[derive(Clone, Debug)]
pub struct ProfileDetails {
    /// `git` or `http`
    pub remote_type: String,
    /// Without a password that could be in it
    pub address: String,
    pub branch: String,
    pub read_only: bool,
    pub has_credentials: bool,
    pub synced_at: DateTime<Utc>,
    pub sync_interval: Duration,
}

impl Profile {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn details(&self) -> Result<ProfileDetails, ProfileError> {
        let config = self.get_config()?;
        let remote = Remote::new(&config.remote_type, &config.config);
        Ok(ProfileDetails {
            address: download::without_login(remote.address),
            branch: config.config.get("branch").cloned().unwrap_or_default(),
            has_credentials: remote.has_credentials,
            remote_type: config.remote_type.clone(),
            read_only: config.read_only,
            synced_at: config.synced_at,
            sync_interval: config.sync_interval,
        })
    }

    fn config_file(&self) -> String {
        self.dir
            .join(PROFILE_CONFIG_FILE_NAME)
            .to_string_lossy()
            .into_owned()
    }

    fn get_config(&self) -> Result<ProfileConfig, ProfileError> {
        get_cached_profile_config(&self.config_file())
    }

    fn pull_with_config(&self, config: &mut ProfileConfig) -> Result<(), ProfileError> {
        Remote::new(&config.remote_type, &config.config).warn_if_exposed(&self.name);
        let result = match config.remote_type.as_str() {
            "http" => {
                let dir = self.data_dir.to_str().unwrap_or("");
                if commons::dir_exists(&self.data_dir) {
                    http_pull(&self.name, dir, &config.config)
                } else {
                    http_setup(&self.name, dir, &config.config)
                }
            }
            "git" => {
                if commons::dir_exists(&self.data_dir) {
                    git_profile::pull(self.data_dir.to_str().unwrap_or(""), &config.config)
                        .map(|only_here| self.report_undone(only_here))
                } else {
                    git_profile::setup(self.data_dir.to_str().unwrap_or(""), &config.config)
                }
            }
            _ => return Err(ProfileError::RemoteTypeDoesNotExist),
        };
        match result {
            Ok(()) => {
                config.write()?;
                self.set_loaded();
                Ok(())
            }
            Err(err) => Err(ProfileError::Message(err)),
        }
    }

    /// Whoever has made these changes believes that others have them too.
    fn report_undone(&self, changes: usize) {
        let (what, they_are) = match changes {
            0 => return,
            1 => ("a change".to_string(), "it is"),
            _ => (format!("{changes} changes"), "they are"),
        };
        notices::add(format!(
            "{what} to the profile {} never got from this computer to the server, so {they_are} undone here",
            self.name
        ));
    }

    /// Nobody updates it again in this process, unless the user wants that.
    fn set_loaded(&self) {
        let dir = self.dir.to_string_lossy().into_owned();
        let mut loaded = PROFILE_LOADED.lock().expect("profile loaded cache lock");
        loaded.insert(dir);
    }

    fn is_loaded(&self) -> bool {
        let loaded = PROFILE_LOADED.lock().expect("profile loaded cache lock");
        loaded.contains(&*self.dir.to_string_lossy())
    }

    /// Only one SLV at a time updates or changes the copy, and all others wait for it. Returns the lock,
    /// and whether somebody else had it. Where files can't be locked, nobody waits.
    fn lock(&self) -> (Option<fs::File>, bool) {
        let lock = open_lock(&self.dir.join(PROFILE_UPDATE_LOCK_FILE_NAME)).ok();
        let is_taken = |lock: &fs::File| matches!(lock.try_lock(), Err(TryLockError::WouldBlock));
        let start = Instant::now();
        let mut has_waited = false;
        while lock.as_ref().is_some_and(is_taken) && start.elapsed() < PATIENCE_WITH_OTHERS {
            has_waited = true;
            thread::sleep(Duration::from_millis(20));
        }
        (lock, has_waited)
    }

    pub fn pull(&mut self) -> Result<(), ProfileError> {
        let _lock = self.lock();
        let mut config = self.get_config()?;
        if !matches!(config.remote_type.as_str(), "http" | "git") {
            return Err(ProfileError::RemoteTypeDoesNotExist);
        }
        config.decrypt()?;
        self.pull_with_config(&mut config)
    }

    /// Updates the copy of the profile if it is too old, once in each process.
    fn pull_on_due(&self) -> Result<(), ProfileError> {
        if commons::dir_exists(&self.data_dir) && self.is_loaded() {
            return Ok(());
        }
        self.pull_if_older_than(self.get_config()?.sync_interval)?;
        self.set_loaded();
        Ok(())
    }

    /// If the copy can't be updated, for example without a network, the old one has to do. Then
    /// nobody waits for the server again right away.
    fn pull_if_older_than(&self, age: Duration) -> Result<(), ProfileError> {
        let failures = || PROFILE_FAILURES.lock().expect("profile failures lock");
        let id = self.dir.to_string_lossy().into_owned();
        let has_copy = || commons::dir_exists(&self.data_dir);
        let start = Utc::now();
        let limit = chrono::Duration::from_std(age).unwrap_or(chrono::Duration::MAX);
        let is_new =
            |synced_at| synced_at >= start || start.signed_duration_since(synced_at) < limit;
        let mut config = self.get_config()?;
        let has_just_failed = failures().get(&id).is_some_and(|at| at.elapsed() < age);
        if has_copy() && (is_new(config.synced_at) || has_just_failed) {
            return Ok(());
        }
        let (_lock, has_waited) = self.lock();
        if has_waited {
            // Somebody else has done the same in the meantime, or at least tried it.
            config = ProfileConfig::load(&config.file)?;
            cache_profile_config(&config);
            if has_copy() && is_new(config.synced_at) {
                return Ok(());
            }
        }
        let (has_copy, synced_at) = (has_copy(), config.synced_at);
        let result = match has_waited && has_copy {
            true => Err(ProfileError::Message(
                "another SLV on this computer has just tried it".to_string(),
            )),
            false => config
                .decrypt()
                .and_then(|()| self.pull_with_config(&mut config)),
        };
        match result {
            Err(error) if has_copy => {
                failures().insert(id, Instant::now());
                notices::add(format!(
                    "the profile {} can't be updated, so its copy from {} is used: {error}",
                    self.name,
                    synced_at.with_timezone(&Local).format("%Y-%m-%d %H:%M")
                ));
                Ok(())
            }
            result => result,
        }
    }

    pub fn is_push_supported(&self) -> bool {
        self.get_config()
            .map(|config| config.remote_type == "git" && !config.read_only)
            .unwrap_or(false)
    }

    /// Finds one of the files that SLV reads or changes in a profile. Whoever can write to the
    /// repository could have put a link there instead, to any file of this user.
    fn find_file(&self, names: &[&str]) -> Result<Option<PathBuf>, ProfileError> {
        for name in names {
            let path = self.data_dir.join(name);
            if fs::symlink_metadata(&path).is_err() {
                continue;
            }
            if !is_inside_repository(&path, &self.data_dir) {
                let problem = "is a link that leads out of the repository";
                return Err(ProfileError::Message(format!(
                    "{name} of the profile {} {problem}",
                    self.name
                )));
            }
            if commons::file_exists(&path) {
                return Ok(Some(path));
            }
        }
        Ok(None)
    }

    fn get_env_manifest(&self) -> Result<EnvManifest, ProfileError> {
        self.pull_on_due()?;
        self.read_env_manifest()
    }

    fn read_env_manifest(&self) -> Result<EnvManifest, ProfileError> {
        if !commons::dir_exists(&self.data_dir) {
            return Err(ProfileError::Message(
                "profile data directory not found".to_string(),
            ));
        }
        let manifest = match self.find_file(ENV_MANIFEST_FILE_NAMES)? {
            Some(path) => EnvManifest::get_manifest(&path.to_string_lossy()),
            None => {
                let path = self.data_dir.join(DEFAULT_ENV_MANIFEST_FILE_NAME);
                EnvManifest::new_manifest(&path.to_string_lossy())
            }
        };
        manifest.map_err(|e| ProfileError::Message(e.to_string()))
    }

    /// What the team has decided for everybody.
    pub fn get_settings(&self) -> Result<Settings, ProfileError> {
        self.pull_on_due()?;
        self.read_settings()
    }

    fn read_settings(&self) -> Result<Settings, ProfileError> {
        let Some(path) = self.find_file(&SETTINGS_FILE_NAMES)? else {
            return Ok(Settings::default());
        };
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let place = format!("the file {file} of the profile {}", self.name);
        let content = fs::read(&path).map_err(|error| error.to_string());
        let settings = content
            .and_then(|content| Settings::parse(&content))
            .map_err(|error| ProfileError::Message(format!("{place} can't be used: {error}")))?;
        if !settings.unknown.is_empty() {
            notices::add(format!(
                "{place} has something in it that this version of SLV doesn't know: {}",
                commons::enumerate(&settings.unknown)
            ));
        }
        Ok(settings)
    }

    /// Whom the team doesn't want to get access to a vault, and what has to happen then. One key of an
    /// environment is enough to know both.
    fn find_strangers(
        &self,
        keys: &[PublicKey],
    ) -> Result<Option<(Action, Vec<PublicKey>)>, ProfileError> {
        if self.get_settings()?.access_only_for_team.is_none() {
            return Ok(None);
        }
        // Somebody may have joined or left the team a moment ago.
        self.pull_if_older_than(NEWEST)?;
        let Some(action) = self.read_settings()?.access_only_for_team else {
            return Ok(None);
        };
        let manifest = self.read_env_manifest()?;
        let team = manifest.get_root().into_iter().chain(manifest.list_envs());
        let team = team.filter_map(|env| env.get_public_key().ok()?.owner());
        let mut known: BTreeSet<_> = team.collect();
        let is_stranger = |key: &&PublicKey| key.owner().is_none_or(|owner| known.insert(owner));
        let strangers: Vec<_> = keys.iter().filter(is_stranger).cloned().collect();
        Ok((!strangers.is_empty()).then_some((action, strangers)))
    }

    pub fn get_root(&self) -> Result<Option<Environment>, ProfileError> {
        let manifest = self.get_env_manifest()?;
        Ok(manifest.get_root().cloned())
    }

    pub fn list_envs(&self) -> Result<Vec<Environment>, ProfileError> {
        let manifest = self.get_env_manifest()?;
        Ok(manifest.list_envs().into_iter().cloned().collect())
    }

    /// The environments of the copy, however old it is. This is for suggestions while somebody
    /// types, which can't wait for a server, and must not ask for access to the keychain.
    pub fn list_known_envs(&self) -> Result<Vec<Environment>, ProfileError> {
        let manifest = self.read_env_manifest()?;
        Ok(manifest.list_envs().into_iter().cloned().collect())
    }

    /// The root environment of the copy, in the same way.
    pub fn get_known_root(&self) -> Result<Option<Environment>, ProfileError> {
        Ok(self.read_env_manifest()?.get_root().cloned())
    }

    pub fn get_env(&self, id: &str) -> Result<Option<Environment>, ProfileError> {
        let manifest = self.get_env_manifest()?;
        Ok(manifest.get_env(id).cloned())
    }

    pub fn search_envs(&self, queries: &[&str]) -> Result<Vec<Environment>, ProfileError> {
        let manifest = self.get_env_manifest()?;
        Ok(manifest.search_envs(queries).into_iter().cloned().collect())
    }

    /// Finds environments that somebody has removed from the profile. Only one in a Git repository
    /// still knows them, and nobody waits long for it.
    pub fn find_former_envs(&self, keys: &[PublicKey]) -> Vec<Environment> {
        let deadline = Instant::now() + PATIENCE_WITH_HISTORY;
        let mut wanted: BTreeSet<_> = keys.iter().filter_map(PublicKey::owner).collect();
        let mut found = Vec::new();
        for name in ENV_MANIFEST_FILE_NAMES {
            if wanted.is_empty() || !self.data_dir.join(".git").exists() {
                break;
            }
            // Without the names, everything else still works.
            let _ = history::visit_versions(&self.data_dir, name, |content| {
                let manifest = serde_yaml::from_slice::<EnvManifest>(content);
                let manifest = manifest.unwrap_or_default();
                for env in manifest
                    .root
                    .into_iter()
                    .chain(manifest.environments.into_values())
                {
                    let owner = env.get_public_key().ok().and_then(|key| key.owner());
                    if owner.is_some_and(|owner| wanted.remove(&owner)) {
                        found.push(env);
                    }
                }
                !wanted.is_empty() && Instant::now() < deadline
            });
        }
        found
    }

    /// Changes the list for everybody.
    pub fn change(&mut self, change: &Change) -> Result<(), ProfileError> {
        self.send(change, false).map(drop)
    }

    /// Leaves the list as it is, and puts the change on a branch of its own, so that others can look at
    /// it first. Nothing comes back if the list is like that already.
    pub fn propose(&mut self, change: &Change) -> Result<Option<Proposal>, ProfileError> {
        self.send(change, true)
    }

    /// Makes a change to the newest list. If others don't have it afterwards, it doesn't stay here either.
    fn send(
        &mut self,
        change: &Change,
        is_proposal: bool,
    ) -> Result<Option<Proposal>, ProfileError> {
        if !self.is_push_supported() {
            return Err(ProfileError::RemotePushNotSupported);
        }
        let _lock = self.lock();
        let mut config = self.get_config()?;
        config.decrypt()?;
        // Mostly, the server has just refused the same change. Then nobody has to wait for it once more.
        let age = Utc::now().signed_duration_since(config.synced_at);
        let is_new = age.to_std().is_ok_and(|age| age < NEWEST) && self.data_dir.is_dir();
        if !(is_proposal && is_new) {
            self.pull_with_config(&mut config)?;
        }
        let mut manifest = self.read_env_manifest()?;
        let (note, branch) = change
            .make(&mut manifest)
            .map_err(|error| ProfileError::Message(error.to_string()))?;
        let dir = self.data_dir.to_str().unwrap_or("");
        let result = match is_proposal {
            true => git_profile::propose(dir, &config.config, &note, &branch),
            false => git_profile::push(dir, &config.config, &note).map(|()| None),
        };
        if (is_proposal || result.is_err()) && git_profile::undo(dir).is_err() {
            // Whoever needs the profile next gets a new copy.
            let _ = fs::remove_dir_all(&self.data_dir);
        }
        result
    }

    /// Why the server hasn't taken a change, for a person who can put it on a branch instead.
    pub fn describe_refusal(&self, reason: &str) -> String {
        let name = &self.name;
        match wants_review(reason) {
            true => format!("Your team reviews changes to the profile {name} first."),
            false => {
                let reason = reason.trim_end_matches('.');
                format!("The server of the profile {name} has refused the change: {reason}.")
            }
        }
    }
}

/// Whether a server has refused a change because others have to look at it first. All kinds of servers
/// say that in their own words, and there can be other reasons, such as a commit without a signature.
fn wants_review(reason: &str) -> bool {
    const WORDS: [&str; 4] = [
        "pull request",
        "merge request",
        "approving review",
        "to protected branch",
    ];
    let reason = reason.to_lowercase();
    WORDS.iter().any(|words| reason.contains(words))
}

/// What should be different in the list of a team.
#[derive(Clone, Debug)]
pub enum Change {
    /// Adds an environment, or replaces what is known about it.
    Put(Environment),
    Root(Environment),
    Remove(Vec<Environment>),
}

/// A change that waits on a branch of its own, until somebody has looked at it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Proposal {
    pub branch: String,
    /// The branch with the list
    pub into: String,
    /// Where to open a pull request, if the server has said that
    pub link: Option<String>,
}

impl Change {
    pub fn envs(&self) -> &[Environment] {
        match self {
            Self::Put(env) | Self::Root(env) => slice::from_ref(env),
            Self::Remove(envs) => envs,
        }
    }

    /// Makes the change. Returns what the history says about it, and a name for its branch. Servers take
    /// the first line as the title of a pull request.
    fn make(&self, list: &mut EnvManifest) -> Result<(String, String), EnvironmentError> {
        let envs = self.envs();
        let (what, name) = match envs {
            [env] => ("the environment ", name_of(env)),
            _ => ("", format!("{} environments", envs.len())),
        };
        let is_known = |env: &Environment| list.get_env(&env.public_key).is_some();
        let (verb, title) = match self {
            Self::Put(env) if is_known(env) => ("change", format!("Change {what}{name}")),
            Self::Put(_) => ("add", format!("Add {what}{name}")),
            Self::Root(_) => ("root", format!("Make {name} the root environment")),
            Self::Remove(_) => ("remove", format!("Remove {what}{name}")),
        };
        match self {
            Self::Put(env) => list.put_env(env.clone())?,
            Self::Root(env) => list.set_root(env.clone())?,
            Self::Remove(envs) => {
                for env in envs {
                    list.delete_env(&env.public_key)?;
                }
            }
        }
        let keys = envs.iter().map(|env| (name_of(env), &env.public_key));
        let keys: String = keys.map(|(name, key)| format!("{name}: {key}\n")).collect();
        let note = format!("{title}\n\n{keys}");
        Ok((note, name_for_branch(&format!("{verb} {name}"))))
    }
}

/// What people call an environment, in one line.
fn name_of(env: &Environment) -> String {
    match env.name.trim().is_empty() {
        true => shorten_key(&env.public_key),
        false => env.name.replace(char::is_control, " "),
    }
}

/// `add Dana (ops)` becomes `add-dana-ops`.
fn name_for_branch(text: &str) -> String {
    let words = text.split(|ch: char| !ch.is_alphanumeric());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    let name = words.join("-").to_lowercase();
    let name: String = name.chars().take(MAX_BRANCH_NAME).collect();
    name.trim_end_matches('-').to_string()
}

/// True if a path is really a place in the repository, and none that belongs to git itself.
fn is_inside_repository(path: &Path, repository: &Path) -> bool {
    let (Ok(path), Ok(repository)) = (fs::canonicalize(path), fs::canonicalize(repository)) else {
        return false;
    };
    let Ok(inner_path) = path.strip_prefix(repository) else {
        return false;
    };
    let is_of_git = |part: &std::ffi::OsStr| part.eq_ignore_ascii_case(".git");
    !inner_path.iter().any(is_of_git)
}

/// With `allow_exposed_credentials`, they may be sent without encryption.
pub fn new(
    profile_name: &str,
    remote_type: &str,
    read_only: bool,
    update_interval: Duration,
    remote_config: BTreeMap<String, String>,
    allow_exposed_credentials: bool,
) -> Result<(), ProfileError> {
    if !is_valid_profile_name(profile_name) {
        return Err(ProfileError::InvalidProfileName);
    }
    if get_remote_type_args(remote_type).is_empty() {
        return Err(ProfileError::RemoteTypeDoesNotExist);
    }
    let remote = Remote::new(remote_type, &remote_config);
    if remote.has_credentials && download::is_exposed(remote.address) && !allow_exposed_credentials
    {
        return Err(ProfileError::ExposedCredentials);
    }
    remote.warn_if_exposed(profile_name);
    init_profile_manager()?;
    // Released at the end, or when the process ends in between.
    let root = profiles_root()?;
    let setup_lock = open_setup_lock(&root);
    let _ = setup_lock.as_ref().map(fs::File::lock_shared);
    let dir = root.join(profile_name);
    fs::create_dir(&dir).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => ProfileError::ProfileExistsAlready,
        _ => ProfileError::Message(format!("error creating profile dir: {error}")),
    })?;
    invalidate_profile_cache(&dir, &dir.join(PROFILE_CONFIG_FILE_NAME).to_string_lossy());
    let data_dir = dir.join(PROFILE_DATA_DIR_NAME);
    let setup_result = match remote_type {
        "http" => http_setup(
            profile_name,
            data_dir.to_str().unwrap_or(""),
            &remote_config,
        ),
        "git" => git_profile::setup(data_dir.to_str().unwrap_or(""), &remote_config),
        _ => Err("remote setup not implemented".to_string()),
    };
    if let Err(err) = setup_result {
        let _ = fs::remove_dir_all(&dir);
        return Err(ProfileError::Message(err));
    }
    let mut config = ProfileConfig {
        file: dir
            .join(PROFILE_CONFIG_FILE_NAME)
            .to_str()
            .unwrap_or("")
            .to_string(),
        remote_type: remote_type.to_string(),
        read_only,
        synced_at: Utc::now(),
        sync_interval: update_interval,
        config: remote_config,
        decrypted: true,
    };
    if let Err(err) = config.write() {
        let _ = fs::remove_dir_all(&dir);
        return Err(err);
    }
    PROFILE_MANAGER_LIST
        .lock()
        .expect("profile manager cache lock")
        .get_or_insert_with(BTreeSet::new)
        .insert(profile_name.to_string());
    if read_active_profile_name()?.is_empty() {
        set_active_profile(profile_name)?;
    }
    Ok(())
}

pub fn get(profile_name: &str) -> Result<Profile, ProfileError> {
    let dir = known_profile_dir(profile_name)?;
    if !dir.exists() {
        return Err(ProfileError::PathDoesNotExist);
    }
    let profile = Profile {
        name: profile_name.to_string(),
        data_dir: dir.join(PROFILE_DATA_DIR_NAME),
        dir,
    };
    profile.get_config()?;
    Ok(profile)
}

pub fn set_active_profile(profile_name: &str) -> Result<(), ProfileError> {
    known_profile_dir(profile_name)?;
    write_active_profile_name(profile_name)
}

pub fn get_active_profile_name() -> Result<String, ProfileError> {
    init_profile_manager()?;
    let active = read_active_profile_name()?;
    if active.is_empty() {
        return Err(ProfileError::NoActiveProfileSet);
    }
    Ok(active)
}

pub fn get_active_profile() -> Result<Profile, ProfileError> {
    init_profile_manager()?;
    let active = read_active_profile_name()?;
    if active.is_empty() {
        return Err(ProfileError::NoActiveProfileSet);
    }
    let profile = get(&active)?;
    Ok(profile)
}

/// The environments of some keys, as far as this computer knows them. That includes those that have
/// left the profile. Nobody asks a server for that.
pub fn find_known_envs(keys: &[PublicKey]) -> Vec<Option<Environment>> {
    let owner_of = |env: &Environment| env.get_public_key().ok()?.owner();
    let profile = get_active_profile().ok();
    let mut known: Vec<Environment> = Environment::get_self().into_iter().collect();
    if let Some(profile) = &profile {
        known.extend(profile.get_known_root().ok().flatten());
        known.extend(profile.list_known_envs().unwrap_or_default());
    }
    let mut by_owner = BTreeMap::new();
    for env in known {
        if let Some(owner) = owner_of(&env) {
            by_owner.entry(owner).or_insert(env);
        }
    }
    let is_unknown = |key: &&PublicKey| key.owner().is_some_and(|key| !by_owner.contains_key(&key));
    let unknown: Vec<_> = keys.iter().filter(is_unknown).cloned().collect();
    let former = profile.map(|profile| profile.find_former_envs(&unknown));
    by_owner.extend(
        former
            .into_iter()
            .flatten()
            .filter_map(|env| Some((owner_of(&env)?, env))),
    );
    let find = |key: &PublicKey| by_owner.get(&key.owner()?).cloned();
    keys.iter().map(find).collect()
}

/// The active profile, if there is one. If it can't be read, that is an error, so that nobody goes on
/// as if there was none.
fn find_active_profile() -> Result<Option<Profile>, ProfileError> {
    // Without a folder for profiles, as in many containers, none of them can be active.
    if !manager_config_path().is_ok_and(|path| path.is_file()) {
        return Ok(None);
    }
    match get_active_profile() {
        Err(ProfileError::NoActiveProfileSet) => Ok(None),
        profile => profile.map(Some),
    }
}

/// The root environment of the active profile, if there are both.
pub fn get_active_root() -> Result<Option<Environment>, ProfileError> {
    match find_active_profile()? {
        Some(profile) => profile.get_root(),
        None => Ok(None),
    }
}

/// Everything that gives access to a vault has to ask this first, because the team of the active
/// profile may have a rule for it. Nothing is new for `readers`, who can open the vault already.
pub fn check_new_readers(readers: &[PublicKey], named: &[PublicKey]) -> Result<(), ProfileError> {
    let is_new = |key: &&PublicKey| !readers.iter().any(|reader| reader.has_same_owner(key));
    let new: Vec<_> = named.iter().filter(is_new).cloned().collect();
    let profile = match new.is_empty() {
        true => None,
        false => find_active_profile()?,
    };
    let Some(profile) = profile else {
        return Ok(());
    };
    let Some((action, strangers)) = profile.find_strangers(&new)? else {
        return Ok(());
    };
    let names = Names::of(strangers.clone());
    let names: Vec<_> = strangers.iter().map(|key| names.name_of(key)).collect();
    let are = if names.len() == 1 { "is" } else { "are" };
    let names = commons::enumerate(&names);
    let problem = format!("{names} {are} not in the profile {}", profile.name);
    match action {
        Action::Block => Err(ProfileError::NotInTeam(problem)),
        Action::Warn => {
            notices::add(format!(
                "{problem}, although only its environments should get access"
            ));
            Ok(())
        }
    }
}

pub fn delete(profile_name: &str) -> Result<(), ProfileError> {
    let dir = known_profile_dir(profile_name)?;
    if read_active_profile_name()? == profile_name {
        return Err(ProfileError::DeletingActiveProfile);
    }
    invalidate_profile_cache(&dir, &dir.join(PROFILE_CONFIG_FILE_NAME).to_string_lossy());
    fs::remove_dir_all(&dir).map_err(|e| ProfileError::Message(e.to_string()))?;
    if let Some(names) = PROFILE_MANAGER_LIST
        .lock()
        .expect("profile manager cache lock")
        .as_mut()
    {
        names.remove(profile_name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    #[test]
    fn durations_are_read_as_they_are_written() {
        for (duration, text) in [
            (Duration::from_secs(0), "0s"),
            (Duration::from_secs(3600), "1h0m0s"),
            (Duration::from_secs(90), "1m30s"),
            (Duration::from_secs(45), "45s"),
        ] {
            assert_eq!(format_duration(duration), text);
            assert_eq!(parse_duration(text).unwrap(), duration);
        }
    }

    type Site = Arc<Mutex<BTreeMap<&'static str, (u16, String)>>>;

    /// A web server with these files, which can change. Returns its address and the names of all files
    /// that somebody has asked for.
    fn serve(site: &Site) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (site, requests) = (site.clone(), Arc::<Mutex<Vec<String>>>::default());
        let seen = requests.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut buffer = [0u8; 2048];
                let length = stream.read(&mut buffer).unwrap();
                let request = String::from_utf8_lossy(&buffer[..length]);
                let name = request.split(['/', ' ']).nth(2).unwrap_or_default();
                seen.lock().unwrap().push(name.to_string());
                let site = site.lock().unwrap();
                let nothing = (404, String::new());
                let (status, body) = site.get(name).unwrap_or(&nothing);
                let length = body.len();
                let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {length}");
                let _ = write!(stream, "{head}\r\nConnection: close\r\n\r\n{body}");
            }
        });
        (address, requests)
    }

    #[test]
    fn a_web_server_can_have_rules_next_to_the_list() {
        let list = "root:\n    publicKey: test\n    name: root\n    type: user\n";
        let site = Site::default();
        let set = |name, status, text: &str| {
            let mut site = site.lock().unwrap();
            site.insert(name, (status, text.to_string()));
        };
        set("environments.yaml", 200, list);
        let (address, requests) = serve(&site);
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_str().unwrap();
        let config = BTreeMap::from([(CONFIG_HTTP_URL_KEY.to_string(), address.clone())]);
        let update = || http_pull("team", dir, &config).unwrap();
        let settings = || http_pull_settings(temp.path(), &address, None);
        let read = |name: &str| fs::read_to_string(temp.path().join(name)).ok();

        // Most servers have no rules, and not all of them say so in the same way.
        http_setup("team", dir, &config).unwrap();
        for (status, text) in [(403, "denied"), (401, ""), (200, " <html>Sign in</html>")] {
            set("settings.yaml", status, text);
            assert_eq!(settings(), Ok(()), "{status}");
        }
        let manifest = EnvManifest::get_manifest(&format!("{dir}/environments.yaml")).unwrap();
        assert_eq!(manifest.get_root().unwrap().name, "root");
        assert!(read("settings.yaml").is_none() && read("settings.yml").is_none());
        set("settings.yaml", 500, "");
        assert!(!settings().unwrap_err().0);

        set("settings.yaml", 200, "accessOnlyForTeam: block\n");
        requests.lock().unwrap().clear();
        update();
        assert_eq!(
            *requests.lock().unwrap(),
            ["environments.yaml", "settings.yaml"]
        );
        assert_eq!(read("settings.yaml").unwrap(), "accessOnlyForTeam: block\n");
        // If something goes wrong later, the rules stay, and the list is up to date.
        for (status, text) in [(403, ""), (500, ""), (200, "<html>")] {
            set("settings.yaml", status, text);
            assert!(settings().unwrap_err().0, "{status}");
            assert!(read("settings.yaml").is_some());
        }
        set("environments.yaml", 200, "environments: {}\n");
        update();
        assert_eq!(read("environments.yaml").unwrap(), "environments: {}\n");
        // With another name, there is never more than one of them.
        site.lock().unwrap().remove("settings.yaml");
        set("settings.yml", 200, "accessOnlyForTeam: warn\n");
        update();
        assert!(read("settings.yaml").is_none());
        assert_eq!(read("settings.yml").unwrap(), "accessOnlyForTeam: warn\n");
        site.lock().unwrap().remove("settings.yml");
        update();
        assert!(read("settings.yml").is_none());
    }

    #[test]
    fn a_team_can_keep_its_vaults_for_itself() {
        let new_env = |name: &str| {
            let (env, mut key) = Environment::new(name, "user", false).unwrap();
            // The other key of the same environment.
            (env, key.public_key(true).unwrap())
        };
        let [
            (root, root_key),
            (bob, bob_key),
            (carol, carol_key),
            (eve, eve_key),
        ] = ["Root", "Bob", "Carol", "Eve"].map(new_env);
        let list = |envs: &[&Environment]| {
            let envs = envs.iter().map(|env| (env.public_key.clone(), env));
            let envs: BTreeMap<_, _> = envs.collect();
            serde_json::json!({ "root": root, "environments": envs }).to_string()
        };
        let site = Site::default();
        let set = |name, text: &str| {
            let mut site = site.lock().unwrap();
            site.insert(name, (200, text.to_string()));
        };
        set("environments.yaml", &list(&[&bob]));
        let (address, requests) = serve(&site);
        let temp = tempfile::tempdir().unwrap();
        let profile = Profile {
            name: "team".to_string(),
            dir: temp.path().to_path_buf(),
            data_dir: temp.path().join("data"),
        };
        let set_age = |minutes: i64| {
            let time = Utc::now() - chrono::Duration::minutes(minutes);
            let config = serde_json::json!({
                "type": "http",
                "syncedAt": time.to_rfc3339(),
                "config": { "url": address },
            });
            invalidate_profile_cache(&profile.dir, &profile.config_file());
            fs::write(profile.config_file(), config.to_string()).unwrap();
            requests.lock().unwrap().clear();
        };
        let asked = || requests.lock().unwrap().len();
        let find = |keys: &[&PublicKey]| -> Option<(Action, Vec<String>)> {
            let keys: Vec<_> = keys.iter().copied().cloned().collect();
            let (action, strangers) = profile.find_strangers(&keys).unwrap()?;
            Some((action, strangers.iter().map(PublicKey::short).collect()))
        };

        // Without a rule, everything stays as it was.
        set_age(0);
        assert_eq!(find(&[&eve_key]), None);
        assert_eq!(asked(), 3);
        set("settings.yaml", "accessOnlyForTeam: warn\n");
        set_age(90);
        let strangers = Some((Action::Warn, vec![eve_key.short()]));
        assert_eq!(find(&[&eve_key, &bob_key, &root_key]), strangers);
        assert_eq!(find(&[&bob_key, &root_key]), None);
        assert_eq!(asked(), 2);
        // Each of them is there with one key, although it has two.
        let other_key = eve.get_public_key().unwrap();
        assert_eq!(find(&[&eve_key, &other_key]), strangers);

        // The copy is only ten minutes old, but in the meantime, Carol has joined and Bob has left.
        set("environments.yaml", &list(&[&carol]));
        set("settings.yaml", "accessOnlyForTeam: block\n");
        assert_eq!(find(&[&carol_key]).unwrap().0, Action::Warn);
        set_age(10);
        assert_eq!(find(&[&carol_key]), None);
        assert_eq!(
            find(&[&bob_key]),
            Some((Action::Block, vec![bob_key.short()]))
        );
        assert_eq!(asked(), 2);
        // Nobody asks the server again after every failure.
        site.lock().unwrap().clear();
        set("environments.yaml", "<html>");
        set_age(10);
        assert_eq!(find(&[&carol_key]), None);
        assert!(find(&[&eve_key]).is_some());
        assert_eq!(asked(), 1);

        // Nobody should believe in a rule that doesn't work.
        let file = profile.data_dir.join("settings.yaml");
        fs::write(file, "accessOnlyForTeam: yes please\n").unwrap();
        let error = profile.find_strangers(&[carol_key]).err().unwrap();
        assert_eq!(
            error.to_string(),
            "the file settings.yaml of the profile team can't be used: accessOnlyForTeam has to be block or warn"
        );
    }

    #[test]
    fn a_change_says_what_it_does() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join(DEFAULT_ENV_MANIFEST_FILE_NAME);
        let mut list = EnvManifest::new_manifest(&file.to_string_lossy()).unwrap();
        let env = |key: &str, name: &str| Environment {
            public_key: key.to_string(),
            name: name.to_string(),
            ..Environment::default()
        };
        let (dana, bob) = (env("KEY-1", "dana"), env("KEY-2", "Bob (ops)"));
        let nameless = env("SLV_EPK_0123456789ABCDEF", " ");
        let mut make = |change: Change| {
            let (note, branch) = change.make(&mut list).unwrap();
            let (title, keys) = note.split_once("\n\n").unwrap();
            (title.to_string(), keys.to_string(), branch)
        };
        let says = |title: &str, keys: &str, branch: &str| {
            (title.to_string(), keys.to_string(), branch.to_string())
        };
        for (change, title, keys, branch) in [
            (
                Change::Put(dana.clone()),
                "Add the environment dana",
                "dana: KEY-1\n",
                "add-dana",
            ),
            (
                Change::Put(dana.clone()),
                "Change the environment dana",
                "dana: KEY-1\n",
                "change-dana",
            ),
            (
                Change::Put(bob.clone()),
                "Add the environment Bob (ops)",
                "Bob (ops): KEY-2\n",
                "add-bob-ops",
            ),
            (
                Change::Put(nameless.clone()),
                "Add the environment SLV_EPK_0123…CDEF",
                "SLV_EPK_0123…CDEF: SLV_EPK_0123456789ABCDEF\n",
                "add-slv-epk-0123-cdef",
            ),
            (
                Change::Root(env("KEY-3", "recovery")),
                "Make recovery the root environment",
                "recovery: KEY-3\n",
                "root-recovery",
            ),
            (
                Change::Remove(vec![dana.clone()]),
                "Remove the environment dana",
                "dana: KEY-1\n",
                "remove-dana",
            ),
            (
                Change::Remove(vec![bob, nameless]),
                "Remove 2 environments",
                "Bob (ops): KEY-2\nSLV_EPK_0123…CDEF: SLV_EPK_0123456789ABCDEF\n",
                "remove-2-environments",
            ),
        ] {
            assert_eq!(make(change), says(title, keys, branch));
        }
        assert!(Change::Remove(vec![dana]).make(&mut list).is_err());
        let list = EnvManifest::get_manifest(&file.to_string_lossy()).unwrap();
        assert_eq!((list.list_envs().len(), list.root.is_some()), (0, true));

        // Everybody can choose a name, and it must not become something else in Git.
        assert_eq!(name_for_branch("add Zoë 山田"), "add-zoë-山田");
        assert_eq!(
            name_for_branch("add ../../main.lock @{0}~"),
            "add-main-lock-0"
        );
        assert_eq!(
            name_for_branch(&format!("add {}", "x-".repeat(99))).len(),
            49
        );
        assert_eq!(
            name_of(&env("KEY", "dana\n\nReviewed-by: bob")),
            "dana  Reviewed-by: bob"
        );
    }

    #[test]
    fn many_servers_say_that_somebody_has_to_look_first() {
        for reason in [
            "protected branch hook declined (GH006: Protected branch update failed for refs/heads/main. Changes must be made through a pull request.)",
            "protected branch hook declined (GH006: Protected branch update failed for refs/heads/main. At least 1 approving review is required by reviewers with write access.)",
            "push declined due to repository rule violations (GH013: Repository rule violations found for refs/heads/main. - Changes must be made through a pull request.)",
            "pre-receive hook declined (GitLab: You are not allowed to push code to protected branches on this project.)",
            "pre-receive hook declined (Gitea: Not allowed to push to protected branch main)",
            "TF402455: Pushes to this branch are not permitted; you must use a pull request to update this branch.",
        ] {
            assert!(wants_review(reason), "{reason}");
        }
        for reason in [
            "failed to update ref",
            "protected branch hook declined (GH006: Protected branch update failed for refs/heads/main. Commits must have verified signatures.)",
            "push declined due to repository rule violations (GH013: Repository rule violations found for refs/heads/main. - Push cannot contain secrets)",
            "pre-receive hook declined (GitLab: Commit message does not follow the pattern)",
        ] {
            assert!(!wants_review(reason), "{reason}");
        }
        let profile = Profile {
            name: "team".to_string(),
            dir: PathBuf::new(),
            data_dir: PathBuf::new(),
        };
        for (reason, sentence) in [
            (
                "Changes must be made through a pull request.",
                "Your team reviews changes to the profile team first.",
            ),
            (
                "This needs the number of a ticket.",
                "The server of the profile team has refused the change: This needs the number of a ticket.",
            ),
        ] {
            assert_eq!(profile.describe_refusal(reason), sentence);
        }
    }

    #[test]
    fn several_programs_update_a_profile_only_once() {
        let site = Site::default();
        let list = "environments: {}\n".to_string();
        site.lock()
            .unwrap()
            .insert("environments.yaml", (200, list));
        let (address, requests) = serve(&site);
        let temp = tempfile::tempdir().unwrap();
        let open = || Profile {
            name: "team".to_string(),
            dir: temp.path().to_path_buf(),
            data_dir: temp.path().join("data"),
        };
        fs::create_dir(open().data_dir).unwrap();
        let set_time = |time: DateTime<Utc>| {
            let config = serde_json::json!({
                "type": "http",
                "syncedAt": time.to_rfc3339(),
                "config": { "url": address },
            });
            fs::write(open().config_file(), config.to_string()).unwrap();
        };
        set_time(Utc::now() - chrono::Duration::hours(2));
        // While somebody else is at it, `in_the_meantime` happens. Returns how old the copy is then.
        let wait_for_other = |in_the_meantime: &dyn Fn()| {
            let lock = open().lock();
            assert!(!lock.1);
            thread::scope(|scope| {
                let waiting = scope.spawn(|| open().pull_if_older_than(Duration::ZERO));
                thread::sleep(Duration::from_millis(100));
                assert!(!waiting.is_finished());
                in_the_meantime();
                drop(lock);
                waiting.join().unwrap().unwrap();
            });
            Utc::now() - open().get_config().unwrap().synced_at
        };
        let (minute, hour) = (chrono::Duration::minutes(1), chrono::Duration::hours(1));
        assert!(wait_for_other(&|| ()) > hour);
        assert!(wait_for_other(&|| set_time(Utc::now())) < minute);
        assert_eq!(*requests.lock().unwrap(), Vec::<String>::new());
        // Nobody has to wait forever for one that is gone, or that never worked.
        assert!(!open().lock().1);
        open().pull_if_older_than(Duration::ZERO).unwrap();
        assert_eq!(requests.lock().unwrap().len(), 3);
    }

    #[test]
    fn profile_config_sensitive_values_encrypt_and_decrypt() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join(".profile.yaml");
        let sk = xipher::SecretKey::new().unwrap();
        let mut config = ProfileConfig {
            file: file.to_str().unwrap().to_string(),
            remote_type: "http".to_string(),
            read_only: false,
            synced_at: Utc::now(),
            sync_interval: DEFAULT_SYNC_INTERVAL,
            config: {
                let mut map = BTreeMap::new();
                map.insert(
                    CONFIG_HTTP_URL_KEY.to_string(),
                    "http://example.test".to_string(),
                );
                map.insert(
                    CONFIG_HTTP_HEADER_KEY.to_string(),
                    "Authorization: Bearer token".to_string(),
                );
                map
            },
            decrypted: true,
        };
        config.write_with_key(Some(&sk)).unwrap();
        let yaml = commons::read_yaml_value(&file).unwrap();
        let stored = yaml["config"][CONFIG_HTTP_HEADER_KEY].as_str().unwrap();
        assert_ne!(stored, "Authorization: Bearer token");
        let ciphertext = base64::engine::general_purpose::STANDARD
            .decode(stored)
            .unwrap();
        assert_eq!(
            sk.decrypt(&ciphertext).unwrap(),
            b"Authorization: Bearer token"
        );
        assert_eq!(
            config.config[CONFIG_HTTP_HEADER_KEY],
            "Authorization: Bearer token"
        );

        // Load the YAML fixture back and decrypt sensitive fields with the same key.
        let reloaded = ProfileConfig::load(file.to_str().unwrap()).unwrap();
        assert_eq!(reloaded.remote_type, "http");
        assert!(!reloaded.read_only);
        assert_eq!(reloaded.sync_interval, DEFAULT_SYNC_INTERVAL);
        assert_eq!(reloaded.config[CONFIG_HTTP_URL_KEY], "http://example.test");
        assert_ne!(
            reloaded.config[CONFIG_HTTP_HEADER_KEY],
            "Authorization: Bearer token"
        );
        let mut reloaded = reloaded;
        reloaded.decrypt_with_key(Some(&sk)).unwrap();
        assert_eq!(
            reloaded.config[CONFIG_HTTP_HEADER_KEY],
            "Authorization: Bearer token"
        );
        // Older versions have to read the file as well.
        assert_eq!(yaml["type"], "http");
        assert_eq!(yaml["readOnly"], false);
        assert_eq!(yaml["syncInterval"], "1h0m0s");
        assert!(yaml["syncedAt"].is_string());
    }
    #[test]
    fn profile_config_without_sensitive_fields_avoids_profile_key_lookup() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(".profile.yaml");
        let mut config = ProfileConfig {
            file: path.to_string_lossy().into_owned(),
            remote_type: "http".to_string(),
            read_only: false,
            synced_at: chrono::Utc::now(),
            sync_interval: DEFAULT_SYNC_INTERVAL,
            config: BTreeMap::from([(
                CONFIG_HTTP_URL_KEY.to_string(),
                "http://example.test".to_string(),
            )]),
            decrypted: false,
        };
        config.write().unwrap();
        let mut loaded = ProfileConfig::load(&config.file).unwrap();
        loaded.decrypt().unwrap();
        config.decrypt().unwrap();
        let yaml = commons::read_yaml_value(&path).unwrap();
        assert_eq!(yaml["config"][CONFIG_HTTP_URL_KEY], "http://example.test");
    }

    #[test]
    fn credentials_need_encryption() {
        let is_exposed = |remote_type: &str, config: &[(&str, &str)]| {
            let config: BTreeMap<_, _> = config
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let remote = Remote::new(remote_type, &config);
            (download::is_exposed(remote.address), remote.has_credentials)
        };
        let http = "http://example.com/x";
        let header = ("auth-header", "X: y");
        assert_eq!(is_exposed("http", &[("url", http), header]), (true, true));
        assert_eq!(is_exposed("http", &[("url", http)]), (true, false));
        let https = "https://example.com/x";
        assert_eq!(is_exposed("http", &[("url", https), header]), (false, true));
        let repo = "http://example.com/x.git";
        let login = [("repo", repo), ("username", "a"), ("token", "b")];
        assert_eq!(is_exposed("git", &login), (true, true));
        let repo = "http://me:secret@example.com/x.git";
        assert_eq!(is_exposed("git", &[("repo", repo)]), (true, true));
        let repo = "git@example.com:x/y.git";
        assert!(!is_exposed("git", &[("repo", repo), ("ssh-key", "k")]).0);
    }

    #[test]
    fn a_git_profile_remembers_who_has_left() {
        let temp = tempfile::tempdir().unwrap();
        let profile = Profile {
            name: "team".to_string(),
            dir: temp.path().to_path_buf(),
            data_dir: temp.path().join("data"),
        };
        let new_env = |name: &str| {
            let (env, mut key) = Environment::new(name, "user", false).unwrap();
            // The same environment, by its other key.
            (env, key.public_key(true).unwrap())
        };
        let [(root, root_key), (bob, bob_key), (_, stranger)] =
            ["Root", "Bob", "Stranger"].map(new_env);
        let keys = [root_key, bob_key, stranger];
        fs::create_dir(&profile.data_dir).unwrap();
        assert!(profile.find_former_envs(&keys).is_empty());

        let git = git2::Repository::init(&profile.data_dir).unwrap();
        let file = profile.data_dir.join(DEFAULT_ENV_MANIFEST_FILE_NAME);
        let commit = |content: &str| {
            fs::write(&file, content).unwrap();
            let mut index = git.index().unwrap();
            let path = Path::new(DEFAULT_ENV_MANIFEST_FILE_NAME);
            index.add_path(path).unwrap();
            let tree = git.find_tree(index.write_tree().unwrap()).unwrap();
            let who = git2::Signature::now("Alice", "alice@example.com").unwrap();
            let parent = git.head().ok().map(|head| head.peel_to_commit().unwrap());
            let parents = Vec::from_iter(&parent);
            git.commit(Some("HEAD"), &who, &who, "x", &tree, &parents)
                .unwrap();
        };
        let environments = BTreeMap::from([(bob.public_key.clone(), bob.clone())]);
        let manifest = serde_json::json!({"root": root, "environments": environments});
        commit(&manifest.to_string());
        commit("nobody can read this: [");
        commit("environments: {}\n");
        let found = profile.find_former_envs(&keys);
        let names: Vec<_> = found.iter().map(|env| &*env.name).collect();
        assert_eq!(names, ["Root", "Bob"]);
        assert!(profile.find_former_envs(&[]).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn links_in_a_profile_stay_inside_of_it() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let profile = Profile {
            name: "team".to_string(),
            dir: temp.path().to_path_buf(),
            data_dir: temp.path().join("data"),
        };
        profile.set_loaded();
        let data = &profile.data_dir;
        fs::create_dir_all(data.join(".git")).unwrap();
        fs::create_dir(data.join("shared")).unwrap();
        let content = "environments: {}\n";
        for file in ["../private.yaml", ".git/config", "shared/all.yaml"] {
            fs::write(data.join(file), content).unwrap();
        }
        let link = data.join(DEFAULT_ENV_MANIFEST_FILE_NAME);
        for target in [
            "../private.yaml",
            "../does-not-exist",
            "shared/../../private.yaml",
            "/etc/hosts",
            ".git/config",
            "environments.yaml",
        ] {
            symlink(target, &link).unwrap();
            let error = profile.list_envs().unwrap_err().to_string();
            assert!(error.contains("leads out of the repository"), "{error}");
            assert!(profile.list_known_envs().is_err());
            fs::remove_file(&link).unwrap();
        }
        symlink("shared/all.yaml", &link).unwrap();
        assert!(profile.list_envs().unwrap().is_empty());
        // The link stays, and the file behind it changes.
        let mut manifest = profile.get_env_manifest().unwrap();
        let env = Environment {
            public_key: "key".to_string(),
            ..Default::default()
        };
        manifest.put_env(env).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(profile.list_envs().unwrap().len(), 1);
        assert_eq!(profile.list_known_envs().unwrap().len(), 1);
    }
}
