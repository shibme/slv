//! What vaults, environments, profiles and SLV itself look like: as text for people, and as data for
//! scripts. The names in the data stay as they are, because scripts rely on them.

use crate::failure::Failure;
use crate::output::{
    Cell, Column, DataFormat, count, date, one_line, print_data, print_table, title, write_out,
};
use chrono::DateTime;
use serde::Serialize;
use slv_core::config;
use slv_core::crypto::{PublicKey, shorten_key};
use slv_core::environments::Environment;
use slv_core::export::timestamp;
use slv_core::notices;
use slv_core::profiles;
use slv_core::vaults::{Vault, get_name_from_file_path};
use std::io::IsTerminal;

/// Everything that SLV tells about an environment.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvDetails {
    name: String,
    email: String,
    #[serde(rename = "type")]
    kind: String,
    tags: Vec<String>,
    public_key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    binding: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    definition: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    secret_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cluster: Option<Cluster>,
}

/// The Kubernetes cluster that an environment belongs to.
#[derive(Serialize)]
pub struct Cluster {
    pub name: String,
    pub address: String,
    pub user: String,
}

impl EnvDetails {
    pub fn of(env: &Environment) -> Self {
        Self {
            name: env.name.clone(),
            email: env.email.clone(),
            kind: env.env_type.clone(),
            tags: env.tags.clone(),
            public_key: env.public_key.clone(),
            binding: env.binding.clone(),
            definition: String::new(),
            secret_key: String::new(),
            cluster: None,
        }
    }

    /// Along with what others need to add the environment to a profile.
    pub fn with_definition(self, definition: impl Into<String>) -> Self {
        Self {
            definition: definition.into(),
            ..self
        }
    }

    pub fn with_secret_key(self, secret_key: String) -> Self {
        Self { secret_key, ..self }
    }

    pub fn with_cluster(self, cluster: Cluster) -> Self {
        Self {
            cluster: Some(cluster),
            ..self
        }
    }

    /// Lines such as `Public Key:`, which scripts look for.
    pub fn to_text(&self) -> String {
        let tags = self.tags.join(", ");
        let mut rows = vec![
            ("Name:", &self.name),
            ("Email:", &self.email),
            ("Tags:", &tags),
            ("Type:", &self.kind),
            ("Public Key:", &self.public_key),
            ("Secret Binding:", &self.binding),
            ("Env Definition:", &self.definition),
            ("Secret Key:", &self.secret_key),
        ];
        if let Some(cluster) = &self.cluster {
            rows.push(("Cluster:", &cluster.name));
            rows.push(("Address:", &cluster.address));
            rows.push(("User:", &cluster.user));
        }
        rows.retain(|(_, value)| !value.is_empty());
        let lines = rows.into_iter();
        lines
            .map(|(label, value)| format!("{label:<17}{}\n", one_line(value)))
            .collect()
    }

    pub fn print(&self, format: Option<DataFormat>) -> Result<(), Failure> {
        match format {
            Some(format) => print_data(format, self),
            None => {
                write_out(self.to_text().as_bytes());
                Ok(())
            }
        }
    }
}

/// A person gets a table with short keys, and everybody else what is complete.
pub fn environments(envs: &[EnvDetails], format: Option<DataFormat>) -> Result<(), Failure> {
    const COLUMNS: [Column; 5] = [
        Column::text("NAME"),
        Column::text("EMAIL"),
        Column::name("TYPE"),
        Column::text("TAGS"),
        Column::name("PUBLIC KEY"),
    ];
    if let Some(format) = format {
        return print_data(format, &envs);
    }
    let has_definitions = envs.iter().any(|env| !env.definition.is_empty());
    if has_definitions || !std::io::stdout().is_terminal() {
        let texts: Vec<String> = envs.iter().map(EnvDetails::to_text).collect();
        write_out(texts.join("\n").as_bytes());
        return Ok(());
    }
    let rows = envs.iter().map(|env| -> Vec<Cell> {
        vec![
            env.name.as_str().into(),
            env.email.as_str().into(),
            env.kind.as_str().into(),
            env.tags.join(", ").into(),
            shorten_key(&env.public_key).into(),
        ]
    });
    print_table(&COLUMNS, &rows.collect::<Vec<_>>());
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VaultDetails {
    file: String,
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    namespace: String,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    kind: String,
    public_key: String,
    /// Without their values, so nobody needs a key for this
    secrets: Vec<SecretDetails>,
    readers: Vec<Reader>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SecretDetails {
    name: String,
    is_plaintext: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    encrypted_at: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    hash: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Reader {
    public_key: String,
    /// The name and the type are only there if this computer knows the environment.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    is_self: bool,
    is_root: bool,
}

/// The readers of some vaults, as far as this computer knows them.
struct People {
    own: Option<PublicKey>,
    root: Option<PublicKey>,
    known: Vec<(PublicKey, Environment)>,
}

impl People {
    fn of(readers: &[PublicKey]) -> Self {
        let key_of = |env: Environment| env.get_public_key().ok();
        // This also updates the copy of the profile if it is too old, so it comes first.
        let root = profiles::get_active_root().ok().flatten();
        let envs = profiles::find_known_envs(readers).into_iter();
        let known = readers.iter().cloned().zip(envs);
        Self {
            own: Environment::get_self().and_then(key_of),
            root: root.and_then(key_of),
            known: known.filter_map(|(key, env)| Some((key, env?))).collect(),
        }
    }

    fn describe(&self, key: &PublicKey) -> Result<Reader, Failure> {
        let is = |other: &Option<PublicKey>| other.as_ref().is_some_and(|o| o.has_same_owner(key));
        let mut known = self.known.iter();
        let env = known.find(|(other, _)| other.has_same_owner(key));
        let env = env.map(|(_, env)| env);
        Ok(Reader {
            public_key: key.to_slv_string()?,
            name: env.map(|env| env.name.clone()),
            kind: env.map(|env| env.env_type.clone()),
            is_self: is(&self.own),
            is_root: is(&self.root),
        })
    }
}

impl VaultDetails {
    fn new(vault: &Vault, file: &str, people: &People) -> Result<Self, Failure> {
        let items = vault.get_all_items()?.into_iter();
        let readers = vault.list_accessors()?;
        Ok(Self {
            file: file.to_string(),
            name: vault.name(),
            namespace: vault.namespace(),
            kind: vault.vault_type.clone(),
            public_key: vault.spec.config.public_key.clone(),
            secrets: items
                .map(|(name, item)| SecretDetails {
                    name,
                    is_plaintext: item.is_plaintext(),
                    encrypted_at: item.encrypted_at().map(timestamp),
                    hash: item.hash(),
                })
                .collect(),
            readers: (readers.iter())
                .map(|key| people.describe(key))
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Shows who can read a vault and what is in it, with the values if it is open.
pub fn vault(vault: &Vault, file: &str, format: Option<DataFormat>) -> Result<(), Failure> {
    const VALUES: [Column; 5] = [
        Column::name("NAME"),
        Column::text("VALUE"),
        Column::name("TYPE"),
        // No value has to be new then: it is encrypted again whenever somebody loses access.
        Column::name("ENCRYPTED"),
        Column::name("HASH"),
    ];
    const READERS: [Column; 3] = [
        Column::name("READER"),
        Column::name("TYPE"),
        Column::text("PUBLIC KEY"),
    ];
    let readers = vault.list_accessors()?;
    let people = People::of(&readers);
    if let Some(format) = format {
        return print_data(format, &VaultDetails::new(vault, file, &people)?);
    }

    let items = vault.get_all_items()?;
    let mut facts = vec![count(items.len(), "value"), count(readers.len(), "reader")];
    if vault.name() != get_name_from_file_path(file) {
        facts.push(format!("name {}", vault.name()));
    }
    if !vault.namespace().is_empty() {
        facts.push(format!("namespace {}", vault.namespace()));
    }
    let facts = one_line(&facts.join(", "));
    write_out(format!("{}    {facts}\n", title(file)).as_bytes());

    let rows = items.iter().map(|(name, item)| -> Vec<Cell> {
        let value = match item.is_plaintext() || !vault.is_locked() {
            // Files end with a line break, and nobody needs an empty line for that.
            true => (item.value_string()).map(|value| value.trim_end_matches(['\r', '\n']).into()),
            false => Ok("(locked)".into()),
        };
        let value = value.unwrap_or_else(|error| {
            notices::add(format!("the value of {name} can't be read: {error}"));
            Cell::problem(error.to_string())
        });
        let encrypted = item.encrypted_at().map(|time| date(&time));
        vec![
            name.as_str().into(),
            value,
            if item.is_plaintext() {
                "plain"
            } else {
                "secret"
            }
            .into(),
            encrypted.unwrap_or_default().into(),
            item.hash().into(),
        ]
    });
    let rows: Vec<_> = rows.collect();
    if !rows.is_empty() {
        write_out(b"\n");
        print_table(&VALUES, &rows);
    }

    let is_terminal = std::io::stdout().is_terminal();
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    for key in &readers {
        let reader = people.describe(key)?;
        let kind = match (reader.is_self, reader.is_root) {
            (true, _) => "self".to_string(),
            (_, true) => "root".to_string(),
            _ => reader.kind.unwrap_or_default(),
        };
        let name = reader.name.unwrap_or_else(|| "(unknown)".to_string());
        let key = match is_terminal {
            true => key.short(),
            false => reader.public_key,
        };
        rows.push(vec![name.into(), kind.into(), key.into()]);
    }
    write_out(b"\n");
    print_table(&READERS, &rows);
    Ok(())
}

/// A vault in a list. One that is broken is no reason to leave out all the others.
#[derive(Serialize)]
#[serde(untagged)]
enum Listed {
    Vault(VaultDetails),
    Broken { file: String, error: String },
}

/// Shows what is in some vaults, and how many can read them.
pub fn vaults(files: Vec<String>, format: Option<DataFormat>) -> Result<(), Failure> {
    const COLUMNS: [Column; 6] = [
        Column::text("FILE"),
        Column::text("NAME"),
        Column::text("NAMESPACE"),
        Column::number("VALUES"),
        Column::number("READERS"),
        Column::text("PROBLEM"),
    ];
    let vaults = files.into_iter().map(|file| {
        let vault = Vault::open(&file);
        (file, vault)
    });
    let vaults: Vec<_> = vaults.collect();
    let readers = vaults.iter().filter_map(|(_, vault)| vault.as_ref().ok());
    let readers = readers.flat_map(|vault| vault.list_accessors().unwrap_or_default());
    // Only the data has names in it.
    let people = format.map(|_| People::of(&readers.collect::<Vec<_>>()));
    if let (Some(format), Some(people)) = (format, people) {
        let listed = vaults.into_iter().map(|(file, vault)| {
            let details = vault
                .map_err(Failure::from)
                .and_then(|vault| VaultDetails::new(&vault, &file, &people));
            match details {
                Ok(details) => Listed::Vault(details),
                Err(Failure { text: error, .. }) => Listed::Broken { file, error },
            }
        });
        return print_data(format, &listed.collect::<Vec<_>>());
    }
    let rows = vaults.into_iter().map(|(file, vault)| -> Vec<Cell> {
        let empty = || Cell::from("");
        match vault.and_then(|vault| Ok((vault.list_accessors()?.len(), vault))) {
            Ok((readers, vault)) => vec![
                file.into(),
                vault.name().into(),
                vault.namespace().into(),
                vault.get_item_names().len().to_string().into(),
                readers.to_string().into(),
                empty(),
            ],
            Err(error) => {
                let problem = Cell::problem(error.to_string());
                vec![file.into(), empty(), empty(), empty(), empty(), problem]
            }
        }
    });
    print_table(&COLUMNS, &rows.collect::<Vec<_>>());
    Ok(())
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfileDetails {
    name: String,
    is_active: bool,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    address: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    branch: String,
    is_read_only: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    synced_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
}

pub fn profiles(names: Vec<String>, format: Option<DataFormat>) -> Result<(), Failure> {
    let active = profiles::get_active_profile_name().unwrap_or_default();
    let Some(format) = format else {
        // A script only wants names.
        let marks_active = std::io::stdout().is_terminal();
        for name in names {
            let mark = match marks_active && name == active {
                true => " (active)",
                false => "",
            };
            write_out(format!("{}{mark}\n", one_line(&name)).as_bytes());
        }
        return Ok(());
    };
    let details = names.into_iter().map(|name| {
        let known = ProfileDetails {
            is_active: name == active,
            ..Default::default()
        };
        let profile = profiles::get(&name);
        match profile.and_then(|profile| Ok((profile.details()?, profile))) {
            Ok((details, profile)) => ProfileDetails {
                name,
                kind: details.remote_type,
                address: details.address,
                branch: details.branch,
                is_read_only: !profile.is_push_supported(),
                synced_at: timestamp(details.synced_at),
                ..known
            },
            Err(error) => ProfileDetails {
                name,
                error: error.to_string(),
                ..known
            },
        }
    });
    print_data(format, &details.collect::<Vec<_>>())
}

const LOGO: &str = r#" ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓
▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓
 ▓▓▓▓▓▓▓▓▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒
   ▓▓▓▓▓▓▓▓▓▓▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒
    ▓▓▓▓▓▓▓▓▓▓▓   ░░░░░▒▒▒▒▒
      ▓▓▓▓▓▓▓▓▓▓ ░░░░░▒▒▒▒
       ▓▓▓▓▓▓▓▓▓▓░░░▒▒▒▒
         ▓▓▓▓▓▓▓▓▓▓▒▒▒▒
           ▓▓▓▓▓▓▓▓▓▓
         ░░░░░▓▓▓▓▓▓▓▓▓
        ░░░░░▒▒▒▓▓▓▓▓▓▓▓
      ░░░░░░▒▒▒  ▓▓▓▓▓▓▓▓▓
    ░░░░░░▒▒▒▒    ▓▓▓▓▓▓▓▓▓▓
   ░░░░░░▒▒▒▒▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓
 ░░░░░░▒▒▒▒▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓
░░░░░▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒
 ░░░▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒

"#;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VersionDetails {
    version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    built_at: Option<String>,
    release: &'static str,
    commit: &'static str,
    website: &'static str,
    platform: String,
    rust_version: &'static str,
}

pub fn version(format: Option<DataFormat>) -> Result<(), Failure> {
    let built_at = DateTime::parse_from_rfc3339(config::COMMIT_DATE).ok();
    let platform = format!("{}/{}", config::os_name(), config::arch_name());
    if let Some(format) = format {
        let details = VersionDetails {
            version: config::VERSION,
            built_at: built_at.map(timestamp),
            release: config::RELEASE_URL,
            commit: config::FULL_COMMIT,
            website: config::WEBSITE,
            platform,
            rust_version: config::RUST_VERSION,
        };
        return print_data(format, &details);
    }
    if std::io::stdout().is_terminal() {
        write_out(LOGO.as_bytes());
    }
    let built_at = built_at.map(|time| date(&time)).unwrap_or_default();
    // Installers and pipelines look for these lines.
    for (label, value) in [
        ("SLV Version", config::VERSION),
        ("Built At", &built_at),
        ("Release", config::RELEASE_URL),
        ("Git Commit", config::FULL_COMMIT),
        ("Web", config::WEBSITE),
        ("Platform", &platform),
        ("Rust Version", config::RUST_VERSION),
    ] {
        write_out(format!("{label:<13}: {value}\n").as_bytes());
    }
    Ok(())
}
