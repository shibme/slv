//! Command-line interface for the Rust port of SLV.

#![forbid(unsafe_code)]

mod output;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::{ArgAction, Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use clap_complete::generate;
use output::{
    TableCell, TableColumn, one_line, print_error, print_file, print_value, render_light_table,
    say, write_out,
};
use slv_core::config;
use slv_core::crypto::PublicKey;
use slv_core::environments::{self, Environment};
use slv_core::envproviders;
use slv_core::export::{self, Entry, Format};
use slv_core::helpers;
use slv_core::input;
use slv_core::notices;
use slv_core::profiles::{self, Profile, ProfileError};
use slv_core::session;
use slv_core::vaults::{Vault, VaultError};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::Path;
use std::time::Duration;

/// SLV — Secure Local Vault: encrypt and share secrets alongside your code
#[derive(Debug, Parser)]
#[command(
    name = "slv",
    bin_name = "slv",
    about = "SLV — Secure Local Vault: encrypt and share secrets alongside your code",
    disable_version_flag = true
)]
struct Cli {
    /// Show version information
    #[arg(short = 'v', long = "version")]
    pub version: bool,
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Show version information
    Version,
    /// Manage SLV system-level settings
    #[command(aliases = ["systems"])]
    System {
        #[command(subcommand)]
        command: SystemCommands,
    },
    /// Manage SLV environments
    #[command(aliases = ["envs", "environment", "environments"])]
    Env {
        #[command(subcommand)]
        command: EnvCommands,
    },
    /// Manage SLV profiles
    #[command(aliases = ["profiles"])]
    Profile {
        #[command(subcommand)]
        command: ProfileCommands,
    },
    /// Manage SLV vaults
    #[command(aliases = ["v", "vaults", "secret", "secrets"])]
    Vault {
        /// Path to the vault file [Should end with .slv.yml or .slv.yaml]
        #[arg(short = 'v', long = "vault", global = true)]
        vault: Option<String>,
        #[command(subcommand)]
        command: Option<VaultCommands>,
    },
    /// Generate the autocompletion script for the specified shell
    #[command(name = "completion")]
    Completion {
        #[arg(value_enum)]
        shell: CompletionShell,
    },
    /// Start the SLV web interface
    #[command(hide = true)]
    Web {
        /// Port to serve the SLV web interface on
        #[arg(short = 'p', long = "port", default_value_t = 0)]
        port: u16,
    },
    /// Start the SLV interactive TUI
    #[command(visible_aliases = ["ui", "interactive", "menu", "dashboard"])]
    Tui,
    /// Hidden dynamic completion helper (Cobra-compatible)
    #[command(name = "__complete", hide = true)]
    Complete {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Hidden dynamic completion helper without descriptions (Cobra-compatible)
    #[command(name = "__completeNoDesc", hide = true)]
    CompleteNoDesc {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
}

#[derive(Debug, Subcommand)]
enum SystemCommands {
    /// Reset the local SLV installation
    #[command(aliases = ["purge", "prune", "clean", "clear"])]
    Reset {
        /// Confirm without prompting
        #[arg(short = 'y', long = "yes")]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum EnvCommands {
    /// Create a new environment
    New(EnvNew),
    /// Add or update an environment in the active profile
    #[command(aliases = ["put"])]
    Add {
        /// Environment definition that begins with SLV_EDS_
        #[arg(short = 'e', long = "env-def", required = true)]
        env_def: String,
        /// Set the environment as the root environment of the active profile
        #[arg(long = "root")]
        root: bool,
    },
    /// List or search environments in the active profile
    #[command(name = "ls", aliases = ["list", "search", "find", "get"])]
    List {
        /// Search query to filter environments by name, email, or tag
        #[arg(short = 's', long = "env-search", value_delimiter = ',')]
        env_search: Vec<String>,
        /// Include the Environment Definition String (EDS) in the output
        #[arg(long = "show-env-def")]
        show_env_def: bool,
    },
    /// Remove an environment from the active profile
    #[command(name = "rm", aliases = ["remove", "delete", "del"])]
    LsRemove {
        #[arg(short = 's', long = "env-search", value_delimiter = ',')]
        env_search: Vec<String>,
        #[arg(short = 'k', long = "env-pubkey", value_delimiter = ',')]
        env_pubkey: Vec<String>,
        #[arg(long = "env-self")]
        env_self: bool,
        #[arg(long = "env-k8s")]
        env_k8s: bool,
    },
    /// Register an existing user environment on this machine as self
    #[command(
        aliases = ["self-set", "register-self", "self-register", "register"],
        name = "set-self"
    )]
    SetSelf {
        #[arg(short = 'e', long = "env-def", required = true)]
        env_def: String,
    },
    /// Show details of an environment from its EDS
    #[command(aliases = ["describe", "view", "display"])]
    Show {
        #[arg(short = 'e', long = "env-def")]
        env_def: Option<String>,
        #[command(subcommand)]
        sub: Option<EnvShowSub>,
    },
}

#[derive(Debug, Subcommand)]
enum EnvShowSub {
    /// Show the root environment of the active profile
    Root,
    /// Show the user environment registered on this machine (self)
    #[command(name = "self", aliases = ["me"])]
    SelfEnv,
    /// Show the environment registered with the current Kubernetes cluster
    #[command(aliases = ["k8s-cluster"], name = "k8s")]
    K8s {
        #[arg(short = 'q', long = "quantum-safe", num_args = 0..=1, require_equals = true, default_missing_value = "true", value_name = "BOOL", value_parser = parse_bool)]
        quantum_safe: Option<bool>,
        #[arg(long = "ecc")]
        ecc: bool,
    },
}

#[derive(Debug, Args)]
struct EnvNew {
    #[arg(short = 'q', long = "quantum-safe", num_args = 0..=1, require_equals = true, default_missing_value = "true", value_name = "BOOL", value_parser = parse_bool, global = true)]
    quantum_safe: Option<bool>,
    #[arg(long = "ecc", global = true)]
    ecc: bool,
    #[command(subcommand)]
    sub: EnvNewSub,
}

#[derive(Debug, Subcommand)]
enum EnvNewSub {
    /// Create a new service environment
    Service(EnvNewService),
    /// Create and register a new user environment on this machine
    #[command(aliases = ["user", "usr", "u"], name = "self")]
    User(EnvNewUser),
}

#[derive(Debug, Args)]
struct EnvNewService {
    #[arg(short = 'n', long = "name", default_value = "", global = true)]
    name: String,
    #[arg(short = 'e', long = "email", default_value = "", global = true)]
    email: String,
    #[arg(short = 't', long = "tags", value_delimiter = ',', global = true)]
    tags: Vec<String>,
    #[arg(long = "add", global = true)]
    add: bool,
    #[command(subcommand)]
    sub: EnvNewServiceSub,
}

#[derive(Debug, Subcommand)]
enum EnvNewServiceSub {
    /// Create a self-managed service environment and return its secret key as plaintext
    #[command(aliases = ["self-managed", "unmanaged"])]
    Direct,
    /// Creates a new service environment using AWS KMS
    Aws {
        #[arg(long = "arn", required = true)]
        arn: String,
        #[arg(long = "rsa-pubkey", allow_hyphen_values = true)]
        rsa_pubkey: Option<String>,
    },
    /// Creates a new service environment using GCP KMS
    Gcp {
        #[arg(long = "resource-name", required = true)]
        resource_name: String,
        #[arg(long = "rsa-pubkey", allow_hyphen_values = true)]
        rsa_pubkey: Option<String>,
    },
    /// Creates a new service environment using Azure Key Vault
    Azure {
        #[arg(long = "vault-url", required = true)]
        vault_url: String,
        #[arg(long = "key-name", required = true)]
        key_name: String,
        #[arg(long = "key-version")]
        key_version: Option<String>,
        #[arg(long = "rsa-pubkey", allow_hyphen_values = true)]
        rsa_pubkey: Option<String>,
    },
}

#[derive(Debug, Args)]
struct EnvNewUser {
    #[arg(short = 'n', long = "name", required = true)]
    name: String,
    #[arg(short = 'e', long = "email", default_value = "")]
    email: String,
    #[arg(short = 't', long = "tags", value_delimiter = ',')]
    tags: Vec<String>,
    #[arg(long = "add")]
    add: bool,
}

#[derive(Debug, Subcommand)]
enum ProfileCommands {
    /// Set up a new profile from a remote source
    #[command(aliases = ["setup"])]
    New {
        #[command(subcommand)]
        sub: ProfileNewSub,
    },
    /// Set a profile as the active profile
    #[command(aliases = ["active", "set-active", "current", "default", "set"], name = "activate")]
    Activate {
        #[arg(short = 'n', long = "name", required = true)]
        name: String,
    },
    /// List all local profiles (the active profile is highlighted)
    #[command(aliases = ["ls"])]
    List,
    /// Sync the active profile with its remote source
    #[command(aliases = ["pull"])]
    Sync,
    /// Remove a local profile
    #[command(name = "rm", aliases = ["remove", "del", "delete"])]
    Delete {
        #[arg(short = 'n', long = "name", required = true)]
        name: String,
    },
}

#[derive(Debug, Subcommand)]
enum ProfileNewSub {
    /// Set up a new profile backed by a git remote
    Git {
        #[arg(short = 'n', long = "name", required = true)]
        name: String,
        #[arg(long = "read-only")]
        read_only: bool,
        #[arg(long = "sync-interval", default_value = "1h0m0s")]
        sync_interval: String,
        #[arg(long = "repo", required = true)]
        repo: String,
        #[arg(long = "branch")]
        branch: Option<String>,
        #[arg(long = "committer-email")]
        committer_email: Option<String>,
        #[arg(long = "committer-name")]
        committer_name: Option<String>,
        #[arg(long = "username")]
        username: Option<String>,
        #[arg(long = "token", allow_hyphen_values = true)]
        token: Option<String>,
        #[arg(long = "ssh-key", allow_hyphen_values = true)]
        ssh_key: Option<String>,
        /// Send the username and the token even if the connection has no encryption
        #[arg(long = "allow-http")]
        allow_http: bool,
    },
    /// Set up a new profile backed by a http remote
    Http {
        #[arg(short = 'n', long = "name", required = true)]
        name: String,
        #[arg(long = "read-only")]
        read_only: bool,
        #[arg(long = "sync-interval", default_value = "1h0m0s")]
        sync_interval: String,
        #[arg(long = "url", required = true)]
        url: String,
        #[arg(long = "auth-header", allow_hyphen_values = true)]
        auth_header: Option<String>,
        /// Send the header even if the connection has no encryption
        #[arg(long = "allow-http")]
        allow_http: bool,
    },
}

#[derive(Debug, Args)]
struct VaultListArgs {
    /// Directory to search for vaults (default: current directory)
    #[arg(short = 'd', long = "dir")]
    dir: Option<String>,
    /// Search for vaults recursively in subdirectories
    #[arg(short = 'r', long = "recursive")]
    recursive: bool,
    /// Show detailed information about each vault
    #[arg(short = 'l', long = "details")]
    details: bool,
}

#[derive(Debug, Subcommand)]
enum VaultCommands {
    /// List all vaults in a directory
    #[command(aliases = ["ls", "find", "search"])]
    List(VaultListArgs),
    /// Creates a new vault
    #[command(aliases = ["create"])]
    New {
        /// Public key(s) of environments to grant access to
        #[arg(short = 'k', long = "env-pubkey", value_delimiter = ',')]
        env_pubkey: Vec<String>,
        /// Search query to filter environments by name, email, or tag
        #[arg(short = 's', long = "env-search", value_delimiter = ',')]
        env_search: Vec<String>,
        /// Use the self environment (the one registered on this machine)
        #[arg(long = "env-self")]
        env_self: bool,
        /// Use the environment registered with the current Kubernetes cluster
        #[arg(long = "env-k8s")]
        env_k8s: bool,
        /// Name for the SLV vault
        #[arg(long = "name")]
        name: Option<String>,
        /// Namespace for the K8s SLV resource
        #[arg(long = "k8s-namespace")]
        k8s_namespace: Option<String>,
        /// Store a partial hash of each secret to enable rotation detection (not recommended — leaks information about secrets)
        #[arg(long = "hash")]
        hash: bool,
        /// Use post-quantum hybrid cryptography (X25519 + ML-KEM-1024); on by default
        #[arg(short = 'q', long = "quantum-safe", num_args = 0..=1, require_equals = true, default_missing_value = "true", value_name = "BOOL", value_parser = parse_bool)]
        quantum_safe: Option<bool>,
        /// Use classic ECC instead of post-quantum (X25519 + ML-KEM-1024)
        #[arg(long = "ecc")]
        ecc: bool,
    },
    /// Update attributes of a vault
    Update {
        /// Name for the SLV vault
        #[arg(long = "name")]
        name: Option<String>,
        /// Namespace for the K8s SLV resource
        #[arg(long = "k8s-namespace")]
        k8s_namespace: Option<String>,
        /// A K8s Secret that needs to be transformed to an SLV vault (Use '-' to read from stdin)
        #[arg(long = "k8s-secret")]
        k8s_secret: Option<String>,
        /// Type of the K8s Secret (e.g. Opaque, kubernetes.io/tls, etc.)
        #[arg(long = "k8s-secret-type")]
        k8s_secret_type: Option<String>,
    },
    /// Add, update, or import secrets into a vault
    #[command(aliases = ["add", "set", "load", "import"])]
    Put {
        /// Name of the item
        #[arg(short = 'n', long = "name")]
        name: Option<String>,
        /// Value of the item to be used (Use - to read from stdin)
        #[arg(long = "value", allow_hyphen_values = true)]
        value: Option<String>,
        /// Secret to be added to the vault
        #[arg(long = "secret", hide = true, allow_hyphen_values = true)]
        secret: Option<String>,
        /// Path to the YAML/JSON/ENV file to be imported
        #[arg(long = "file")]
        file: Option<String>,
        /// Store the value as plaintext (use only for non-sensitive config values)
        #[arg(long = "plaintext")]
        plaintext: bool,
        /// Overwrite the secret if it already exists
        #[arg(long = "force")]
        force: bool,
    },
    /// Get one or more secrets from a vault, or export the vault in a chosen format
    #[command(aliases = ["show", "view", "read", "export", "dump"])]
    Get {
        /// Name of the item
        #[arg(short = 'n', long = "name")]
        name: Option<String>,
        /// Encode the returned value as base64
        #[arg(long = "base64")]
        base64: bool,
        /// Returns the vault values with metadata
        #[arg(long = "with-metadata")]
        with_metadata: bool,
        /// Output format: json, yaml, or envar
        #[arg(long = "format")]
        format: Option<String>,
    },
    /// Run a command or shell with vault secrets loaded as environment variables
    #[command(aliases = ["shell", "session", "venv", "virtualenv"])]
    Run {
        /// Prefix to prepend to each secret name when exporting as an environment variable
        #[arg(long = "prefix")]
        prefix: Option<String>,
        /// Command to run in the shell
        #[arg(short = 'c', long = "command")]
        command: Option<String>,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Remove one or more secrets from a vault
    #[command(name = "rm", aliases = ["del", "remove", "delete", "destroy", "erase"])]
    Delete {
        /// Name of the item
        #[arg(short = 'n', long = "name", required = true)]
        names: Vec<String>,
    },
    /// Move secrets from a YAML/JSON/text file into a vault and replace them with references
    #[command(aliases = ["reference"])]
    Ref {
        /// Path to the YAML/JSON/blob file to be referenced
        #[arg(long = "file", required = true)]
        file: String,
        /// Name of the item
        #[arg(short = 'n', long = "name")]
        name: Option<String>,
        /// Show the substitution result without writing to the file
        #[arg(long = "preview")]
        preview: bool,
        /// Overwrite the secret if it already exists
        #[arg(long = "force")]
        force: bool,
    },
    /// Replace SLV references in a file with the actual values from the vault
    Deref {
        /// Path to the YAML/JSON/blob file to be referenced
        #[arg(long = "file", required = true)]
        file: String,
        /// Show the substitution result without writing to the file
        #[arg(long = "preview")]
        preview: bool,
    },
    /// Manage access to a vault
    #[command(aliases = ["rights", "privilege", "permission", "permissions"])]
    Access {
        /// Public key(s) of environments to grant access to
        #[arg(short = 'k', long = "env-pubkey", value_delimiter = ',', global = true)]
        env_pubkey: Vec<String>,
        /// Search query to filter environments by name, email, or tag
        #[arg(short = 's', long = "env-search", value_delimiter = ',', global = true)]
        env_search: Vec<String>,
        /// Use the self environment (the one registered on this machine)
        #[arg(long = "env-self", global = true)]
        env_self: bool,
        /// Use the environment registered with the current Kubernetes cluster
        #[arg(long = "env-k8s", global = true)]
        env_k8s: bool,
        /// Use post-quantum hybrid cryptography (X25519 + ML-KEM-1024); on by default (used with k8s environment)
        #[arg(short = 'q', long = "quantum-safe", num_args = 0..=1, require_equals = true, default_missing_value = "true", value_name = "BOOL", value_parser = parse_bool, global = true)]
        quantum_safe: Option<bool>,
        /// Use classic ECC instead of post-quantum (X25519 + ML-KEM-1024)
        #[arg(long = "ecc", global = true)]
        ecc: bool,
        #[command(subcommand)]
        sub: Option<VaultAccessSub>,
    },
}

#[derive(Debug, Subcommand)]
enum VaultAccessSub {
    /// Grants read access to a vault for the given environments/public keys
    #[command(aliases = ["allow", "add", "share"])]
    Grant,
    /// Remove access to a vault for the given environments/public keys
    #[command(name = "rm", aliases = ["remove", "deny", "revoke", "restrict", "delete", "del"])]
    Remove,
}

const VERSION_ART: &str = r#" ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓  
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
 ░░░▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒▒   "#;

fn show_vault(vault: &Vault) -> Result<(), String> {
    let items = vault.get_all_items().map_err(|e| e.to_string())?;
    let hash_found = items.values().any(|item| !item.hash().is_empty());
    let mut headers: Vec<&str> = vec!["Name", "Value", "Type", "Encrypted At"];
    if hash_found {
        headers.push("Hash");
    }
    let mut data_rows = Vec::new();
    for (name, item) in &items {
        let value = if vault.is_locked() {
            "(Locked)".to_string()
        } else {
            item.value_string()
                .map_err(|e| format!("error getting value for {name}: {e}"))?
        };
        let item_type = if item.is_plaintext() {
            "Plain Text"
        } else {
            "Secret"
        };
        let encrypted_at = item
            .encrypted_at()
            .map(|dt| {
                dt.with_timezone(&chrono::Local)
                    .format("%d-%b-%Y %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|| "N/A".to_string());
        let mut row = vec![
            TableCell::plain(name),
            TableCell::plain(value),
            TableCell::plain(item_type),
            TableCell::plain(encrypted_at),
        ];
        if hash_found {
            row.push(TableCell::plain(item.hash()));
        }
        data_rows.push(row);
    }
    say!("Vault Name: {}", vault.name());
    say!("Vault Data:");
    write_out(render_light_table(&headers, &data_rows, None).as_bytes());

    let accessors = vault.list_accessors().map_err(|e| e.to_string())?;
    let profile = profiles::get_active_profile().ok();
    let root = profile.as_ref().and_then(|p| p.get_root().ok().flatten());
    let self_env = Environment::get_self();
    let mut access_rows = Vec::new();
    for accessor in accessors {
        let pub_key = accessor.to_slv_string().map_err(|e| e.to_string())?;
        let (kind, name) = if self_env
            .as_ref()
            .is_some_and(|env| env.public_key == pub_key)
        {
            ("Self".to_string(), self_env.as_ref().unwrap().name.clone())
        } else if root.as_ref().is_some_and(|env| env.public_key == pub_key) {
            ("Root".to_string(), root.as_ref().unwrap().name.clone())
        } else if let Some(profile) = &profile
            && let Ok(Some(env)) = profile.get_env(&pub_key)
        {
            (
                if env.env_type == environments::USER {
                    "User".to_string()
                } else {
                    "Service".to_string()
                },
                env.name,
            )
        } else {
            ("Unknown".to_string(), String::new())
        };
        access_rows.push(vec![
            TableCell::plain(pub_key),
            TableCell::plain(kind),
            TableCell::plain(name),
        ]);
    }
    say!("Accessible by:");
    let table = render_light_table(&["Public Key", "Type", "Name"], &access_rows, None);
    write_out(table.as_bytes());
    Ok(())
}

pub fn version_info() -> String {
    let committed_at = chrono::DateTime::parse_from_rfc3339(config::COMMIT_DATE)
        .ok()
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%d %b %Y %I:%M:%S %p %Z")
                .to_string()
        })
        .unwrap_or_default();
    format!(
        "{VERSION_ART}\n\
SLV (Secure Local Vault) : Securely store, share, and access secrets alongside the codebase.\n\
-------------------------------------------------\n\
SLV Version  : {}\n\
Built At     : {}\n\
Release      : {}\n\
Git Commit   : {}\n\
Web          : {}\n\
Platform     : {}/{}\n\
Rust Version : {}",
        config::VERSION,
        committed_at,
        config::RELEASE_URL,
        config::FULL_COMMIT,
        config::WEBSITE,
        config::go_os(),
        config::go_arch(),
        config::RUST_VERSION
    )
}

fn show_env(env: &Environment, include_eds: bool, omit_binding_from_eds: bool) {
    show_env_with_def(env, include_eds, omit_binding_from_eds, None);
}

fn show_env_with_def(
    env: &Environment,
    include_eds: bool,
    omit_binding_from_eds: bool,
    original_def: Option<&str>,
) {
    let mut rows: Vec<(&str, String)> = vec![
        ("Public Key:", env.public_key.clone()),
        ("Name:", env.name.clone()),
        ("Email:", env.email.clone()),
        ("Tags:", format!("[{}]", env.tags.join(" "))),
        ("Type:", env.env_type.clone()),
    ];
    if !env.binding.is_empty() {
        rows.push(("Secret Binding:", env.binding.clone()));
    }
    let width = rows.iter().map(|(l, _)| l.len()).max().unwrap_or(0) + 2;
    for (label, value) in rows {
        say!("{label:<width$}{}", one_line(&value));
    }
    let generated_def = env.to_def_str(omit_binding_from_eds).ok();
    let def = original_def.or(generated_def.as_deref());
    if include_eds && let Some(def) = def {
        say!("------------------------------------------------------------");
        say!("{:<17}{}", "Env Definition:", def);
    }
}

fn bool_flag(value: Option<bool>) -> bool {
    value.unwrap_or(true)
}

fn require_vault(vault: &Option<String>) -> Result<String, String> {
    vault
        .clone()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "required flag(s) \"vault\" not set".to_string())
}

fn unlock_vault(vault: &mut Vault) -> Result<(), String> {
    if vault.is_locked() {
        let key = session::get_secret_key().map_err(|e| e.to_string())?;
        vault.unlock(&key).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Notices go where they don't mix with the output that a script reads.
fn show_notices() {
    for notice in notices::take() {
        print_error(&format!("Warning: {notice}"));
    }
}

/// Asks before something is replaced or deleted. A person may decline, which is no error.
/// If nobody is at the terminal, a script has to learn that nothing has happened.
fn confirm(question: &str, expected: &str, otherwise: &str) -> Result<bool, String> {
    let confirmed = input::get_confirmation(question, expected).unwrap_or(false);
    if !confirmed && !input::is_interactive() {
        say!();
        return Err(otherwise.to_string());
    }
    Ok(confirmed)
}

fn resolve_public_keys(
    pubkeys: &[String],
    searches: &[String],
    self_flag: bool,
    k8s_flag: bool,
    root: bool,
    pq: bool,
) -> Result<Vec<PublicKey>, String> {
    if pubkeys.is_empty() && searches.is_empty() && !self_flag && !k8s_flag {
        return Err("specify at least one of the following flags:\n --env-search [search keyword]\n --env-pubkey [env public key]\n --env-self\n --env-k8s".to_string());
    }
    let mut keys = Vec::new();
    for pk_str in pubkeys {
        keys.push(PublicKey::from_string(pk_str).map_err(|e| e.to_string())?);
    }
    if !searches.is_empty() {
        let profile = profiles::get_active_profile().map_err(|e| e.to_string())?;
        let queries: Vec<&str> = searches.iter().map(String::as_str).collect();
        let envs = profile.search_envs(&queries).map_err(|e| e.to_string())?;
        for env in envs {
            keys.push(PublicKey::from_string(&env.public_key).map_err(|e| e.to_string())?);
        }
    }
    if self_flag && let Some(self_env) = Environment::get_self() {
        keys.push(PublicKey::from_string(&self_env.public_key).map_err(|e| e.to_string())?);
    }
    if k8s_flag {
        let pk = session::get_cluster_public_key(pq).map_err(|e| e.to_string())?;
        keys.push(PublicKey::from_string(&pk).map_err(|e| e.to_string())?);
    }
    if keys.is_empty() {
        return Err("no matching environments found".to_string());
    }
    if root {
        let root_env = profiles::get_active_root()
            .map_err(|error| format!("the root environment can't be read: {error}"))?;
        if let Some(root_env) = root_env {
            keys.push(PublicKey::from_string(&root_env.public_key).map_err(|e| e.to_string())?);
        }
    }
    Ok(keys)
}

/// The words that older versions, which were written in Go, take for yes and no.
fn parse_bool(text: &str) -> Result<bool, String> {
    match text {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Ok(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Ok(false),
        _ => Err("use true or false".to_string()),
    }
}

/// Reads the options in every way that those versions do: `--force=true` is `--force`, and an
/// option that comes twice has its last value.
fn with_all_styles(command: clap::Command) -> clap::Command {
    let read_flag = |arg: clap::Arg| match arg.get_action() {
        ArgAction::SetTrue => arg
            .action(ArgAction::Set)
            .num_args(0..=1)
            .require_equals(true)
            .default_missing_value("true")
            .default_value("false")
            .value_parser(parse_bool),
        _ => arg,
    };
    command
        .args_override_self(true)
        .mut_args(read_flag)
        .mut_subcommands(with_all_styles)
}

fn parse_args<I, T>(args: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let parse = |args: &[OsString]| {
        let mut matches = with_all_styles(Cli::command()).try_get_matches_from(args)?;
        Cli::from_arg_matches_mut(&mut matches)
    };
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    parse(&args).or_else(|error| {
        if !error.use_stderr() {
            // The help doesn't need to know more than one way.
            return Err(Cli::try_parse_from(&args).err().unwrap_or(error));
        }
        // Up to v0.28.0, `-q false` was the same as `-q=false`.
        let mut joined: Vec<OsString> = Vec::new();
        for arg in &args {
            match joined.last_mut() {
                Some(option)
                    if (*option == "-q" || *option == "--quantum-safe")
                        && (*arg == "true" || *arg == "false") =>
                {
                    option.push("=");
                    option.push(arg);
                }
                _ => joined.push(arg.clone()),
            }
        }
        parse(&joined).map_err(|_| error)
    })
}

fn find_subcommand<'a>(cmd: &'a clap::Command, name: &str) -> Option<&'a clap::Command> {
    cmd.get_subcommands()
        .find(|sub| sub.get_name() == name || sub.get_all_aliases().any(|alias| alias == name))
}

fn completion_directive(value: u8) -> (&'static str, &'static str) {
    match value {
        0 => ("0", "ShellCompDirectiveDefault"),
        4 => ("4", "ShellCompDirectiveNoFileComp"),
        _ => ("1", "ShellCompDirectiveError"),
    }
}

fn emit_completions(lines: &[(String, Option<String>)], directive: u8, include_desc: bool) {
    for (name, desc) in lines {
        if include_desc && let Some(desc) = desc {
            say!("{name}\t{desc}");
        } else {
            say!("{name}");
        }
    }
    let (code, label) = completion_directive(directive);
    say!(":{code}");
    print_error(&format!("Completion ended with directive: {label}"));
}

fn vault_flag_value(words: &[String]) -> Option<String> {
    let mut value = None;
    let mut idx = 0;
    while idx < words.len() {
        let word = &words[idx];
        if word == "-v" || word == "--vault" {
            if let Some(next) = words.get(idx + 1) {
                value = Some(next.clone());
            }
            idx += 2;
            continue;
        }
        if let Some(v) = word.strip_prefix("--vault=") {
            value = Some(v.to_string());
        }
        idx += 1;
    }
    value
}

fn handle_dynamic_complete(args: Vec<String>, include_desc: bool) -> Result<(), String> {
    let root = Cli::command();
    let prefix = args.last().cloned().unwrap_or_default();
    let words: &[String] = if args.is_empty() {
        &[]
    } else {
        &args[..args.len() - 1]
    };
    let mut ancestors: Vec<&clap::Command> = vec![&root];
    let mut current: &clap::Command = &root;
    for word in words {
        if word.starts_with('-') {
            continue;
        }
        if let Some(sub) = find_subcommand(current, word) {
            current = sub;
            ancestors.push(sub);
        }
    }
    let command_path: Vec<&str> = ancestors.iter().map(|cmd| cmd.get_name()).collect();

    if let Some(prev) = words.last() {
        match prev.as_str() {
            "-v" | "--vault" => {
                match helpers::list_vault_files("", true) {
                    Ok(mut files) => {
                        files.sort();
                        let lines: Vec<(String, Option<String>)> = files
                            .into_iter()
                            .filter(|f| f.starts_with(&prefix))
                            .map(|f| (f, None))
                            .collect();
                        emit_completions(&lines, 0, include_desc);
                    }
                    Err(_) => emit_completions(&[], 1, include_desc),
                }
                return Ok(());
            }
            "-n" | "--name" => {
                let is_profile_cmd = command_path.get(1).is_some_and(|name| *name == "profile");
                if is_profile_cmd {
                    let mut profiles = profiles::list().unwrap_or_default();
                    profiles.sort();
                    let lines = profiles
                        .into_iter()
                        .filter(|name| name.starts_with(&prefix))
                        .map(|name| (name, None))
                        .collect::<Vec<_>>();
                    emit_completions(&lines, 4, false);
                    return Ok(());
                }
                if command_path.get(1).is_some_and(|name| *name == "vault") {
                    let Some(vault_path) = vault_flag_value(words) else {
                        emit_completions(&[], 1, include_desc);
                        return Ok(());
                    };
                    match Vault::open(&vault_path) {
                        Ok(vault) => {
                            let mut names = vault.get_item_names();
                            names.sort();
                            let lines = names
                                .into_iter()
                                .filter(|name| name.starts_with(&prefix))
                                .map(|name| (name, None))
                                .collect::<Vec<_>>();
                            emit_completions(&lines, 4, false);
                        }
                        Err(_) => emit_completions(&[], 1, include_desc),
                    }
                    return Ok(());
                }
            }
            _ => {}
        }
        if prev.starts_with('-') {
            // Flag value without a registered completion function: default file completion.
            emit_completions(&[], 0, include_desc);
            return Ok(());
        }
    }

    let required_flag_names = |path: &[&str]| -> Vec<&'static str> {
        let mut names = Vec::new();
        match path {
            ["slv", "vault", ..] => {
                names.push("vault");
                if path.len() == 3 {
                    match path[2] {
                        "rm" => names.push("name"),
                        "ref" | "deref" => names.push("file"),
                        _ => {}
                    }
                }
            }
            ["slv", "env", "show", ..] => names.push("env-def"),
            ["slv", "env", "add"] => names.push("env-def"),
            ["slv", "env", "set-self"] => names.push("env-def"),
            ["slv", "env", "new", "self"] => names.push("name"),
            ["slv", "env", "new", "service", rest @ ..] => {
                names.push("name");
                match rest.first().copied() {
                    Some("aws") => names.push("arn"),
                    Some("gcp") => names.push("resource-name"),
                    Some("azure") => {
                        names.push("vault-url");
                        names.push("key-name");
                    }
                    _ => {}
                }
            }
            ["slv", "profile", "activate" | "rm" | "new", rest @ ..] => {
                names.push("name");
                match rest.first().copied() {
                    Some("http") => names.push("url"),
                    Some("git") => names.push("repo"),
                    _ => {}
                }
            }
            _ => {}
        }
        names
    };
    let flag_was_changed = |long: &str, short: Option<char>| -> bool {
        let long_form = format!("--{long}");
        words.iter().any(|word| {
            word == &long_form
                || word.starts_with(&format!("{long_form}="))
                || short.is_some_and(|ch| word == &format!("-{ch}"))
        })
    };
    let find_flag = |name: &str| -> Option<&clap::Arg> {
        for cmd in ancestors.iter().rev() {
            if let Some(arg) = cmd.get_arguments().find(|arg| arg.get_long() == Some(name)) {
                return Some(arg);
            }
        }
        None
    };
    let required_names = required_flag_names(&command_path);
    let mut required_lines: Vec<(String, Option<String>)> = Vec::new();
    for name in required_names {
        let Some(arg) = find_flag(name) else {
            continue;
        };
        if flag_was_changed(name, arg.get_short()) {
            continue;
        }
        let help = arg.get_help().map(|s| s.to_string());
        let long_label = format!("--{name}");
        if long_label.starts_with(&prefix) {
            required_lines.push((long_label, help.clone()));
        }
        if let Some(short) = arg.get_short() {
            let short_label = format!("-{short}");
            if short_label.starts_with(&prefix) {
                required_lines.push((short_label, help));
            }
        }
    }
    required_lines.sort_by(|a, b| a.0.cmp(&b.0));
    let prefix_is_flag = prefix.starts_with('-');
    if prefix_is_flag && !required_lines.is_empty() {
        emit_completions(&required_lines, 4, include_desc);
        return Ok(());
    }
    let mut candidates: Vec<(String, Option<String>)> = Vec::new();
    let mut has_subcommands = false;
    if prefix_is_flag {
        let mut flag_lines: Vec<(String, Option<String>)> = Vec::new();
        let mut seen_flags = std::collections::BTreeSet::new();
        for (cmd_idx, cmd) in ancestors.iter().enumerate() {
            let is_current = cmd_idx + 1 == ancestors.len();
            for arg in cmd.get_arguments() {
                if arg.is_hide_set() {
                    continue;
                }
                if !is_current && !arg.is_global_set() {
                    continue;
                }
                if let Some(long) = arg.get_long() {
                    if matches!(long, "help" | "version") {
                        continue;
                    }
                    let label = format!("--{long}");
                    if label.starts_with(&prefix) && seen_flags.insert(label.clone()) {
                        let help = arg.get_help().map(|s| s.to_string());
                        flag_lines.push((label, help));
                    }
                }
                if let Some(short) = arg.get_short() {
                    if short == 'h' {
                        continue;
                    }
                    let label = format!("-{short}");
                    if label.starts_with(&prefix) && seen_flags.insert(label.clone()) {
                        let help = arg.get_help().map(|s| s.to_string());
                        flag_lines.push((label, help));
                    }
                }
            }
        }
        flag_lines.sort_by(|a, b| a.0.cmp(&b.0));
        candidates = flag_lines;
    } else {
        for sub in current.get_subcommands() {
            if sub.is_hide_set() {
                continue;
            }
            let name = sub.get_name().to_string();
            if !name.starts_with(&prefix) {
                continue;
            }
            has_subcommands = true;
            let about = sub.get_about().map(|s| s.to_string());
            candidates.push((name, about));
        }
        if current.get_name() == "slv"
            && "help".starts_with(&prefix)
            && !candidates.iter().any(|(n, _)| n == "help")
        {
            has_subcommands = true;
            candidates.push((
                "help".to_string(),
                Some("Help about any command".to_string()),
            ));
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));
        candidates.extend(required_lines);
    }
    let directive = if prefix_is_flag || has_subcommands {
        4
    } else {
        0
    };
    emit_completions(&candidates, directive, include_desc);
    Ok(())
}

fn run_inner(cli: Cli) -> Result<(), String> {
    if cli.version {
        say!("{}", version_info());
        return Ok(());
    }
    let Some(command) = cli.command else {
        let _ = Cli::command().print_help();
        say!();
        return Ok(());
    };
    match command {
        Commands::Version => {
            say!("{}", version_info());
            Ok(())
        }
        Commands::Completion { shell } => {
            let cmd = &mut Cli::command();
            let mut buffer = Vec::new();
            let target = match shell {
                CompletionShell::Bash => clap_complete::Shell::Bash,
                CompletionShell::Zsh => clap_complete::Shell::Zsh,
                CompletionShell::Fish => clap_complete::Shell::Fish,
                CompletionShell::Powershell => clap_complete::Shell::PowerShell,
                CompletionShell::Elvish => clap_complete::Shell::Elvish,
            };
            generate(target, cmd, "slv", &mut buffer);
            write_out(&buffer);
            Ok(())
        }
        Commands::Complete { args } => handle_dynamic_complete(args, true),
        Commands::CompleteNoDesc { args } => handle_dynamic_complete(args, false),
        Commands::Web { port } => slv_api::run(port).map_err(|e| e.to_string()),
        Commands::Tui => slv_tui::run().map_err(|e| e.to_string()),
        Commands::System { command } => match command {
            SystemCommands::Reset { yes } => {
                let self_env = Environment::get_self();
                let mut confirmed = yes;
                if !confirmed || self_env.is_some() {
                    if let Some(env) = &self_env {
                        say!(
                            "You have a registered environment. Consider backing it up before continuing:"
                        );
                        show_env(env, true, true);
                    }
                    confirmed = confirm(
                        "Are you sure you wish to proceed? (yes/no): ",
                        "yes",
                        "nothing was reset, because nobody has confirmed it",
                    )?;
                }
                if confirmed {
                    config::reset_app_data_dir().map_err(|e| e.to_string())?;
                    say!("System reset successful");
                } else {
                    say!("System reset aborted");
                }
                Ok(())
            }
        },
        Commands::Env { command } => handle_env(command),
        Commands::Profile { command } => handle_profile(command),
        Commands::Vault { vault, command } => handle_vault(vault, command),
    }
}

fn handle_env(command: EnvCommands) -> Result<(), String> {
    match command {
        EnvCommands::New(new) => {
            let pq = bool_flag(new.quantum_safe) && !new.ecc;
            match new.sub {
                EnvNewSub::Service(service) => {
                    let add_to_profile = service.add;
                    if service.name.is_empty() {
                        return Err("required flag(s) \"name\" not set".to_string());
                    }
                    match service.sub {
                        EnvNewServiceSub::Direct => {
                            let profile = profile_to_change(add_to_profile, "adding")?;
                            let (mut env, secret_key) =
                                Environment::new(&service.name, environments::SERVICE, pq)
                                    .map_err(|e| e.to_string())?;
                            env.set_email(&service.email);
                            env.add_tags(&service.tags);
                            show_env(&env, true, false);
                            // The only copy of the key must not get lost if something fails now.
                            say!("\nSecret Key:\t {}", secret_key.to_slv_string());
                            add_to_profile_if_wanted(profile, env)?;
                        }
                        EnvNewServiceSub::Aws { arn, rsa_pubkey } => {
                            let mut inputs = BTreeMap::new();
                            inputs.insert("arn".to_string(), arn);
                            if let Some(v) = rsa_pubkey {
                                inputs.insert("rsa-pubkey".to_string(), v);
                            }
                            create_provider_env(
                                "aws",
                                &service.name,
                                &service.email,
                                &service.tags,
                                inputs,
                                pq,
                                add_to_profile,
                            )?;
                        }
                        EnvNewServiceSub::Gcp {
                            resource_name,
                            rsa_pubkey,
                        } => {
                            let mut inputs = BTreeMap::new();
                            inputs.insert("resource-name".to_string(), resource_name);
                            if let Some(v) = rsa_pubkey {
                                inputs.insert("rsa-pubkey".to_string(), v);
                            }
                            create_provider_env(
                                "gcp",
                                &service.name,
                                &service.email,
                                &service.tags,
                                inputs,
                                pq,
                                add_to_profile,
                            )?;
                        }
                        EnvNewServiceSub::Azure {
                            vault_url,
                            key_name,
                            key_version,
                            rsa_pubkey,
                        } => {
                            let mut inputs = BTreeMap::new();
                            inputs.insert("vault-url".to_string(), vault_url);
                            inputs.insert("key-name".to_string(), key_name);
                            if let Some(v) = key_version {
                                inputs.insert("key-version".to_string(), v);
                            }
                            if let Some(v) = rsa_pubkey {
                                inputs.insert("rsa-pubkey".to_string(), v);
                            }
                            create_provider_env(
                                "azure",
                                &service.name,
                                &service.email,
                                &service.tags,
                                inputs,
                                pq,
                                add_to_profile,
                            )?;
                        }
                    }
                }
                EnvNewSub::User(user) => {
                    let self_env = Environment::get_self();
                    if let Some(env) = &self_env {
                        show_env(env, true, true);
                        if !confirm(
                            "You are already registered as an environment, this will replace the existing environment. Proceed? (yes/no): ",
                            "yes",
                            "the existing environment was not replaced, because nobody has confirmed it",
                        )? {
                            say!("Operation aborted");
                            return Ok(());
                        }
                    }
                    let profile = profile_to_change(user.add, "adding")?;
                    let policy = input::PasswordPolicy::default();
                    let password = input::new_password_from_user(Some(&policy))?;
                    let mut inputs = BTreeMap::new();
                    inputs.insert(
                        "password".to_string(),
                        String::from_utf8_lossy(&password).into_owned(),
                    );
                    let mut env = envproviders::new_env(
                        "password",
                        &user.name,
                        environments::USER,
                        &inputs,
                        pq,
                    )
                    .map_err(|e| e.to_string())?;
                    env.set_email(&user.email);
                    env.add_tags(&user.tags);
                    env.set_as_self().map_err(|e| e.to_string())?;
                    show_env(&env, true, true);
                    say!("Successfully registered as self environment");
                    say!(
                        "Please save the Secret Binding somewhere safe — it is required to access this environment and cannot be recovered if lost."
                    );
                    add_to_profile_if_wanted(profile, env)?;
                }
            }
            Ok(())
        }
        EnvCommands::Add { env_def, root } => {
            let mut profile = writable_profile("adding")?;
            let env = Environment::from_def_str(&env_def).map_err(|e| e.to_string())?;
            if root {
                let name = env.name.clone();
                profile.set_root(env).map_err(|e| e.to_string())?;
                say!(
                    "Successfully set {} as root environment for profile {}",
                    name,
                    profile.name()
                );
            } else {
                profile.put_env(env).map_err(|e| e.to_string())?;
                say!(
                    "Successfully added environment to profile ({})",
                    profile.name()
                );
            }
            Ok(())
        }
        EnvCommands::List {
            env_search,
            show_env_def,
        } => {
            let profile = profiles::get_active_profile().map_err(|e| e.to_string())?;
            let envs = if env_search.is_empty() {
                profile.list_envs().map_err(|e| e.to_string())?
            } else {
                let queries: Vec<&str> = env_search.iter().map(String::as_str).collect();
                profile.search_envs(&queries).map_err(|e| e.to_string())?
            };
            for (i, env) in envs.iter().enumerate() {
                show_env(env, show_env_def, false);
                if i + 1 < envs.len() {
                    say!();
                }
            }
            Ok(())
        }
        EnvCommands::LsRemove {
            env_pubkey,
            env_search,
            env_self,
            env_k8s,
        } => {
            let mut profile = writable_profile("deleting")?;
            let mut envs: Vec<Environment> = Vec::new();
            for key in
                resolve_public_keys(&env_pubkey, &env_search, env_self, env_k8s, false, true)?
            {
                let key = key.to_slv_string().map_err(|e| e.to_string())?;
                if let Some(env) = profile.get_env(&key).map_err(|e| e.to_string())?
                    && !envs.iter().any(|known| known.public_key == env.public_key)
                {
                    envs.push(env);
                }
            }
            if envs.is_empty() {
                return Err("no matching environments found".to_string());
            }
            for env in &envs {
                show_env(env, false, false);
                say!();
            }
            if !confirm(
                "Delete the above environment(s)? (yes/no): ",
                "yes",
                "no environment was deleted, because nobody has confirmed it",
            )? {
                say!("Operation aborted");
                return Ok(());
            }
            for env in envs {
                profile
                    .delete_env(&env.public_key)
                    .map_err(|e| e.to_string())?;
                say!("Environment {} deleted successfully", env.name);
            }
            Ok(())
        }
        EnvCommands::SetSelf { env_def } => {
            let mut env = Environment::from_def_str(&env_def).map_err(|e| e.to_string())?;
            if env.env_type != environments::USER {
                return Err("only user environments can be registered as self".to_string());
            }
            if env.binding.is_empty() {
                env.binding = input::get_visible_input("Enter the secret binding: ")?;
            }
            env.set_as_self().map_err(|e| e.to_string())?;
            show_env(&env, true, true);
            say!("Successfully registered self environment");
            Ok(())
        }
        EnvCommands::Show { env_def, sub } => {
            if let Some(sub) = sub {
                match sub {
                    EnvShowSub::Root => {
                        let profile = profiles::get_active_profile().map_err(|e| e.to_string())?;
                        match profile.get_root().map_err(|e| e.to_string())? {
                            Some(env) => show_env(&env, true, false),
                            None => say!("No environment registered as root."),
                        }
                    }
                    EnvShowSub::SelfEnv => match Environment::get_self() {
                        Some(env) => show_env(&env, true, true),
                        None => say!("No environment registered as self."),
                    },
                    EnvShowSub::K8s { quantum_safe, ecc } => {
                        let (name, address, user) =
                            session::get_k8s_cluster_info().map_err(|e| e.to_string())?;
                        let pq = bool_flag(quantum_safe) && !ecc;
                        let pk = session::get_cluster_public_key(pq).map_err(|e| e.to_string())?;
                        let mut shown = false;
                        if let Ok(profile) = profiles::get_active_profile()
                            && let Ok(Some(env)) = profile.get_env(&pk)
                        {
                            show_env(&env, false, false);
                            shown = true;
                        }
                        if !shown {
                            say!("Public Key: {pk}");
                        }
                        say!("\nK8s Cluster Info:");
                        say!("Name   : {name}");
                        say!("Address: {address}");
                        say!("User   : {user}");
                    }
                }
            } else {
                let env_def =
                    env_def.ok_or_else(|| "required flag(s) \"env-def\" not set".to_string())?;
                let env = Environment::from_def_str(&env_def).map_err(|e| e.to_string())?;
                show_env_with_def(&env, true, false, Some(&env_def));
            }
            Ok(())
        }
    }
}

fn create_provider_env(
    provider_id: &str,
    name: &str,
    email: &str,
    tags: &[String],
    inputs: BTreeMap<String, String>,
    pq: bool,
    add_to_profile: bool,
) -> Result<(), String> {
    let profile = profile_to_change(add_to_profile, "adding")?;
    let mut env = envproviders::new_env(provider_id, name, environments::SERVICE, &inputs, pq)
        .map_err(|e| e.to_string())?;
    env.set_email(email);
    env.add_tags(tags);
    show_env(&env, true, false);
    add_to_profile_if_wanted(profile, env)
}

/// The active profile, if it is possible to change it.
fn writable_profile(change: &str) -> Result<Profile, String> {
    let profile = profiles::get_active_profile().map_err(|e| e.to_string())?;
    match profile.is_push_supported() {
        true => Ok(profile),
        false => Err(format!(
            "profile ({}) does not support {change} environments",
            profile.name()
        )),
    }
}

fn profile_to_change(wanted: bool, change: &str) -> Result<Option<Profile>, String> {
    wanted.then(|| writable_profile(change)).transpose()
}

fn add_to_profile_if_wanted(profile: Option<Profile>, env: Environment) -> Result<(), String> {
    let Some(mut profile) = profile else {
        return Ok(());
    };
    profile.put_env(env).map_err(|e| {
        format!(
            "the environment was not added to profile ({}): {e}",
            profile.name()
        )
    })?;
    say!(
        "Successfully added the environment to profile ({})",
        profile.name()
    );
    Ok(())
}

fn parse_interval(value: &str) -> Result<Duration, String> {
    profiles::parse_go_duration(value)
}

fn handle_profile(command: ProfileCommands) -> Result<(), String> {
    match command {
        ProfileCommands::New { sub } => match sub {
            ProfileNewSub::Http {
                name,
                read_only,
                sync_interval,
                url,
                auth_header,
                allow_http,
            } => {
                let mut config_map = BTreeMap::new();
                config_map.insert("url".to_string(), url);
                if let Some(header) = auth_header {
                    config_map.insert("auth-header".to_string(), header);
                }
                profiles::new(
                    &name,
                    "http",
                    read_only,
                    parse_interval(&sync_interval)?,
                    config_map,
                    allow_http,
                )
                .map_err(|error| match error {
                    ProfileError::ExposedCredentials => {
                        format!("{error}, or --allow-http if that is no problem")
                    }
                    error => error.to_string(),
                })?;
                say!("Created profile {name} from remote (http)");
                Ok(())
            }
            ProfileNewSub::Git {
                name,
                read_only,
                sync_interval,
                repo,
                branch,
                committer_email,
                committer_name,
                username,
                token,
                ssh_key,
                allow_http,
            } => {
                let mut config_map = BTreeMap::new();
                config_map.insert("repo".to_string(), repo);
                if let Some(v) = branch {
                    config_map.insert("branch".to_string(), v);
                }
                if let Some(v) = committer_email {
                    config_map.insert("committer-email".to_string(), v);
                }
                if let Some(v) = committer_name {
                    config_map.insert("committer-name".to_string(), v);
                }
                if let Some(v) = username {
                    config_map.insert("username".to_string(), v);
                }
                if let Some(v) = token {
                    config_map.insert("token".to_string(), v);
                }
                if let Some(v) = ssh_key {
                    config_map.insert("ssh-key".to_string(), v);
                }
                profiles::new(
                    &name,
                    "git",
                    read_only,
                    parse_interval(&sync_interval)?,
                    config_map,
                    allow_http,
                )
                .map_err(|error| match error {
                    ProfileError::ExposedCredentials => {
                        format!("{error}, or --allow-http if that is no problem")
                    }
                    error => error.to_string(),
                })?;
                say!("Created profile {name} from remote (git)");
                Ok(())
            }
        },
        ProfileCommands::Activate { name } => {
            profiles::list().map_err(|e| e.to_string())?;
            if !profiles::list().map_err(|e| e.to_string())?.contains(&name) {
                return Err(format!("profile {name} not found"));
            }
            profiles::set_active_profile(&name).map_err(|e| e.to_string())?;
            say!("Successfully set {name} as the active profile");
            Ok(())
        }
        ProfileCommands::List => {
            let profiles_list = profiles::list().map_err(|e| e.to_string())?;
            let active = profiles::get_active_profile_name().unwrap_or_default();
            for profile_name in profiles_list {
                match std::io::stdout().is_terminal() && profile_name == active {
                    // A script only wants names.
                    true => say!("{profile_name} (active)"),
                    false => say!("{profile_name}"),
                }
            }
            Ok(())
        }
        ProfileCommands::Sync => {
            let mut profile = profiles::get_active_profile().map_err(|e| e.to_string())?;
            profile.pull().map_err(|e| e.to_string())?;
            say!(
                "Profile {} is updated from remote successfully",
                profile.name()
            );
            Ok(())
        }
        ProfileCommands::Delete { name } => {
            profiles::delete(&name).map_err(|e| e.to_string())?;
            say!("Deleted profile:  {name}");
            Ok(())
        }
    }
}

fn handle_vault(vault_flag: Option<String>, command: Option<VaultCommands>) -> Result<(), String> {
    let Some(command) = command else {
        let vault_file = require_vault(&vault_flag)?;
        let mut vault = Vault::open(&vault_file).map_err(|e| e.to_string())?;
        if let Ok(secret_key) = session::get_secret_key() {
            let _ = vault.unlock(&secret_key);
        }
        return show_vault(&vault);
    };
    match command {
        VaultCommands::List(args) => {
            let dir = match args.dir {
                Some(d) => d,
                None => std::env::current_dir()
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .into_owned(),
            };
            let vault_files = helpers::list_vault_files(&dir, args.recursive)?;
            if vault_files.is_empty() {
                say!("No vaults found in the specified directory.");
                return Ok(());
            }
            say!("Found {} vault(s):\n", vault_files.len());
            if args.details {
                let columns = [
                    TableColumn {
                        min_width: 20,
                        max_width: Some(35),
                        align_right: false,
                    },
                    TableColumn {
                        min_width: 10,
                        max_width: Some(20),
                        align_right: false,
                    },
                    TableColumn {
                        min_width: 10,
                        max_width: Some(15),
                        align_right: false,
                    },
                    TableColumn {
                        min_width: 8,
                        max_width: Some(8),
                        align_right: true,
                    },
                    TableColumn {
                        min_width: 10,
                        max_width: Some(10),
                        align_right: true,
                    },
                ];
                let mut rows = Vec::new();
                for vault_file in &vault_files {
                    let full_path = Path::new(&dir).join(vault_file);
                    match Vault::open(full_path.to_str().unwrap_or("")) {
                        Ok(vault) => {
                            let accessors = vault.list_accessors().map(|a| a.len()).unwrap_or(0);
                            let name = if vault.name().is_empty() {
                                "-".to_string()
                            } else {
                                vault.name()
                            };
                            let namespace = if vault.namespace().is_empty() {
                                "-".to_string()
                            } else {
                                vault.namespace()
                            };
                            rows.push(vec![
                                TableCell::plain(vault_file.clone()),
                                TableCell::plain(name),
                                TableCell::plain(namespace),
                                TableCell::plain(vault.get_item_names().len().to_string()),
                                TableCell::plain(accessors.to_string()),
                            ]);
                        }
                        Err(_) => rows.push(vec![
                            TableCell::plain(vault_file.clone()),
                            TableCell::red("(Error loading)"),
                            TableCell::plain("-"),
                            TableCell::plain("-"),
                            TableCell::plain("-"),
                        ]),
                    }
                }
                let headers = ["Vault File", "Name", "Namespace", "Secrets", "Accessors"];
                write_out(render_light_table(&headers, &rows, Some(&columns)).as_bytes());
                say!();
            } else {
                for vault_file in vault_files {
                    say!("  • {vault_file}");
                }
                say!("\nUse 'slv vault list --details' to see more information.");
            }
            Ok(())
        }
        VaultCommands::New {
            env_pubkey,
            env_search,
            env_self,
            env_k8s,
            name,
            k8s_namespace,
            hash,
            quantum_safe,
            ecc,
        } => {
            let vault_file = require_vault(&vault_flag)?;
            let pq = bool_flag(quantum_safe) && !ecc;
            let public_keys =
                resolve_public_keys(&env_pubkey, &env_search, env_self, env_k8s, true, pq)?;
            let resolved_name = name.unwrap_or_default();
            let mut final_file = vault_file;
            if !final_file.ends_with(".slv")
                && !final_file.ends_with(".slv.yaml")
                && !final_file.ends_with(".slv.yml")
            {
                final_file.push_str(".slv.yaml");
            }
            let namespace = k8s_namespace.unwrap_or_default();
            let _ = Vault::new(
                &final_file,
                &resolved_name,
                &namespace,
                hash,
                pq,
                &public_keys,
            )
            .map_err(|e| e.to_string())?;
            say!("Created vault: {final_file}");
            Ok(())
        }
        VaultCommands::Update {
            name,
            k8s_namespace,
            k8s_secret,
            k8s_secret_type,
        } => {
            let vault_file = require_vault(&vault_flag)?;
            let mut vault = Vault::open(&vault_file).map_err(|e| e.to_string())?;
            let k8s_data = match k8s_secret {
                Some(path) => {
                    if path.ends_with(".yaml") || path.ends_with(".yml") || path.ends_with(".json")
                    {
                        Some(std::fs::read(&path).map_err(|e| e.to_string())?)
                    } else if path == "-" {
                        Some(input::read_buffer_from_stdin(
                            "Enter the Kubernetes Secret as YAML/JSON: ",
                        ))
                    } else {
                        return Err("invalid Kubernetes Secret resource file (expected .yaml/.yml/.json or '-')".to_string());
                    }
                }
                None => None,
            };
            vault
                .update(
                    name.as_deref().unwrap_or(""),
                    k8s_namespace.as_deref().unwrap_or(""),
                    k8s_secret_type.as_deref().unwrap_or(""),
                    k8s_data.as_deref(),
                )
                .map_err(|e| e.to_string())?;
            say!(
                "Vault {} transformed to K8s resource {}",
                vault_file,
                vault.name()
            );
            Ok(())
        }
        VaultCommands::Put {
            name,
            value,
            secret,
            file,
            plaintext,
            force,
        } => {
            let vault_file = require_vault(&vault_flag)?;
            if secret.is_some() {
                print_error("Flag --secret has been deprecated, use --value instead");
            }
            let mut vault = Vault::open(&vault_file).map_err(|e| e.to_string())?;
            let mut item_value = value
                .filter(|v| !v.is_empty())
                .or(secret)
                .unwrap_or_default();
            let item_name = name;
            if let Some(item_name) = item_name.clone() {
                if !force && vault.item_exists(&item_name) {
                    let exists =
                        format!("the name {item_name} already exists. Use --force to replace it");
                    // The question would take a value from the input for the answer.
                    if item_value == "-" {
                        return Err(exists);
                    }
                    if !confirm(
                        "Secret already exists. Do you wish to overwrite it? (y/n): ",
                        "y",
                        &exists,
                    )? {
                        say!("Operation aborted");
                        return Ok(());
                    }
                }
                let secret_bytes = match item_value.as_str() {
                    "" => input::get_multi_line_hidden_input(&format!(
                        "Enter the secret value for {item_name}: "
                    ))?,
                    "-" => input::read_buffer_from_stdin(""),
                    _ => item_value.clone().into_bytes(),
                };
                if item_value.is_empty() {
                    item_value.clear();
                }
                vault
                    .put(&item_name, &secret_bytes, !plaintext)
                    .map_err(|e| e.to_string())?;
                say!("Successfully added/updated secret {item_name} into the vault {vault_file}");
            }
            if file.is_none() && item_name.is_some() {
                return Ok(());
            }
            let (import_data, source) = match &file {
                Some(file) => {
                    let data = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
                    (data, format!(" from {file}"))
                }
                None => {
                    let prompt = "Enter the YAML/JSON/ENV data to import: ";
                    (input::get_multi_line_hidden_input(prompt)?, String::new())
                }
            };
            let count = vault
                .import(&import_data, force, true)
                .map_err(|e| e.to_string())?;
            if count == 0 {
                say!("There is nothing to import{source}");
            } else {
                say!("Successfully imported secrets{source} into the vault {vault_file}");
            }
            Ok(())
        }
        VaultCommands::Get {
            name,
            base64,
            with_metadata,
            format,
        } => {
            let vault_file = require_vault(&vault_flag)?;
            let mut vault = Vault::open(&vault_file).map_err(|e| e.to_string())?;
            let format = match format.as_deref() {
                None | Some("") => None,
                Some(text) => {
                    let format = Format::from_name(text);
                    if format.is_none() {
                        notices::add(format!(
                            "there is no format {text:?}. Use json, yaml or envar"
                        ));
                    }
                    format
                }
            };
            if with_metadata && !matches!(format, Some(Format::Json | Format::Yaml)) {
                notices::add("--with-metadata only has an effect along with --format json or yaml");
            }
            if format.is_none() && name.is_none() {
                unlock_vault(&mut vault)?;
                return show_vault(&vault);
            }
            let mut entries = read_entries(&mut vault, name.as_deref())?;
            if base64 {
                for entry in &mut entries {
                    entry.value = STANDARD.encode(&entry.value).into_bytes();
                }
            }
            let mut output = match format {
                Some(format) => export::export(format, &entries, with_metadata)?,
                None => entries.swap_remove(0).value,
            };
            if format != Some(Format::Envar) {
                output.push(b'\n');
            }
            print_value(&output);
            Ok(())
        }
        VaultCommands::Run {
            prefix,
            command,
            args,
        } => {
            let vault_file = require_vault(&vault_flag)?;
            let mut vault = Vault::open(&vault_file).map_err(|e| e.to_string())?;
            unlock_vault(&mut vault)?;
            let prefix = prefix.unwrap_or_default();
            let variables =
                export::command_environment(&vault, &prefix).map_err(|e| e.to_string())?;
            let (shell, command_name, command_args) = if !args.is_empty() {
                (false, args[0].clone(), args[1..].to_vec())
            } else {
                let explicit_command = command.as_deref().filter(|cmd| !cmd.is_empty());
                let shell_mode = explicit_command.is_none();
                let cmd_line = match explicit_command {
                    Some(cmd) => cmd.to_string(),
                    None => {
                        let env_shell = std::env::var("SHELL").unwrap_or_default();
                        if env_shell.is_empty() {
                            if cfg!(windows) {
                                "cmd".to_string()
                            } else {
                                return Err(
                                    "No supported shell found (set SHELL or pass --command)"
                                        .to_string(),
                                );
                            }
                        } else {
                            env_shell
                        }
                    }
                };
                let parts: Vec<String> = cmd_line.split_whitespace().map(str::to_string).collect();
                if parts.len() == 1 {
                    (shell_mode, parts[0].clone(), Vec::new())
                } else if parts.is_empty() {
                    return Err(
                        "No supported shell found (set SHELL or pass --command)".to_string()
                    );
                } else {
                    (shell_mode, parts[0].clone(), parts[1..].to_vec())
                }
            };
            let mut cmd = std::process::Command::new(&command_name);
            cmd.args(&command_args);
            cmd.env_clear().envs(variables);
            cmd.stdin(std::process::Stdio::inherit())
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::inherit());
            let full_command = if command_args.is_empty() {
                command_name.clone()
            } else {
                format!("{} {}", command_name, command_args.join(" "))
            };
            if shell {
                say!(
                    "Initialized SLV session with secrets loaded as environment variables from the vault {vault_file}."
                );
            } else {
                say!(
                    "Running command [{full_command}] with secrets loaded as environment variables from the vault {vault_file}."
                );
            }
            if !prefix.is_empty() {
                say!("Please note that the secret names are prefixed with {prefix}");
            }
            show_notices();
            let status = cmd
                .status()
                .map_err(|error| format!("{command_name}: {error}"))?;
            if !status.success() {
                let code = exit_code(status);
                if shell {
                    say!("SLV session for the vault {vault_file} terminated with exit code {code}");
                } else {
                    say!("Command [{full_command}] terminated with exit code {code}");
                }
                std::process::exit(code);
            }
            if shell {
                say!("SLV session for the vault {vault_file} ended successfully");
            } else {
                say!("Command [{full_command}] ended successfully");
            }
            Ok(())
        }
        VaultCommands::Delete { names } => {
            let vault_file = require_vault(&vault_flag)?;
            let mut vault = Vault::open(&vault_file).map_err(|e| e.to_string())?;
            // Several names can be in one text, unless there is an old item that is called so.
            let split = |name: &String| match vault.item_exists(name) {
                true => vec![name.clone()],
                false => name.split(',').map(str::to_string).collect(),
            };
            let names: Vec<String> = names.iter().flat_map(split).collect();
            vault.delete_items(&names).map_err(|e| e.to_string())?;
            say!(
                "Successfully deleted secrets [{}] from vault {vault_file}",
                names.join(" ")
            );
            Ok(())
        }
        VaultCommands::Ref {
            file,
            name,
            preview,
            force,
        } => {
            let vault_file = require_vault(&vault_flag)?;
            let mut vault = Vault::open(&vault_file).map_err(|e| e.to_string())?;
            unlock_vault(&mut vault)?;
            let name = name.unwrap_or_default();
            let result = vault
                .ref_file(&file, &name, force, true, preview)
                .map_err(|error| match error {
                    VaultError::ItemNameRequired => {
                        "please provide --name since the file is neither json nor yaml".to_string()
                    }
                    VaultError::ItemExistsAlready => "conflict found. please use the --name flag to set a different name or --force flag to overwrite them.".to_string(),
                    error => error.to_string(),
                })?;
            if preview {
                print_file(result.content.as_bytes());
            } else if result.count == 0 {
                say!("There is no text to move in {file}");
            } else if result.format.is_empty() {
                say!("Auto referenced {file} with vault {vault_file}");
            } else {
                say!(
                    "Auto referenced {file} ({}) with vault {vault_file}",
                    result.format
                );
            }
            Ok(())
        }
        VaultCommands::Deref { file, preview } => {
            let vault_file = require_vault(&vault_flag)?;
            let mut vault = Vault::open(&vault_file).map_err(|e| e.to_string())?;
            unlock_vault(&mut vault)?;
            let result = vault.deref(&file, preview).map_err(|e| e.to_string())?;
            if preview {
                print_file(&result);
            } else {
                say!("Dereferenced {file} with the vault {vault_file}");
            }
            Ok(())
        }
        VaultCommands::Access {
            env_pubkey,
            env_search,
            env_self,
            env_k8s,
            quantum_safe,
            ecc,
            sub,
        } => {
            let Some(sub) = sub else {
                let mut cmd = Cli::command();
                if let Some(vault) = cmd.find_subcommand_mut("vault")
                    && let Some(access) = vault.find_subcommand_mut("access")
                {
                    let help = access.render_long_help().to_string();
                    write_out(help.as_bytes());
                }
                return Ok(());
            };
            let vault_file = require_vault(&vault_flag)?;
            let pq = bool_flag(quantum_safe) && !ecc;
            // The root environment gets access along with others, but never loses it along with them.
            let root = matches!(sub, VaultAccessSub::Grant);
            let keys = resolve_public_keys(&env_pubkey, &env_search, env_self, env_k8s, root, pq)?;
            let mut vault = Vault::open(&vault_file).map_err(|e| e.to_string())?;
            let secret_key = session::get_secret_key().map_err(|e| e.to_string())?;
            vault.unlock(&secret_key).map_err(|e| e.to_string())?;
            match sub {
                VaultAccessSub::Grant => {
                    for public_key in keys {
                        vault.share(&public_key).map_err(|e| e.to_string())?;
                    }
                    say!("Added vault access: {vault_file}");
                }
                VaultAccessSub::Remove => {
                    match vault.revoke(&keys, pq).map_err(|e| e.to_string())? {
                        0 => say!("Nobody of them had access to the vault {vault_file}"),
                        _ => say!("Revoked vault access: {vault_file}"),
                    }
                }
            }
            Ok(())
        }
    }
}

/// The exit code of a command, or what a shell reports if a signal has ended it.
fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(1)
}

/// Reads one item, which is an error if it doesn't exist, or all of them.
fn read_entries(vault: &mut Vault, name: Option<&str>) -> Result<Vec<Entry>, String> {
    let items = match name {
        None => {
            unlock_vault(vault)?;
            vault.get_all_items().map_err(|e| e.to_string())?
        }
        Some(name) => {
            let item = vault.get(name).map_err(|error| match error {
                VaultError::ItemNotFound => format!("item {name} not found"),
                error => error.to_string(),
            })?;
            if !item.is_plaintext() {
                unlock_vault(vault)?;
            }
            BTreeMap::from([(name.to_string(), item)])
        }
    };
    let entries = items.iter().map(|(name, item)| {
        Entry::new(name, item).map_err(|e| format!("error getting value for {name}: {e}"))
    });
    entries.collect()
}

pub fn run() -> i32 {
    let cli = match parse_args(std::env::args_os()) {
        Ok(cli) => cli,
        Err(err) => {
            let exit_code = if err.use_stderr() { 1 } else { 0 };
            let _ = err.print();
            return exit_code;
        }
    };
    let result = run_inner(cli);
    show_notices();
    match result {
        Ok(()) => 0,
        Err(err) => {
            print_error(&err);
            1
        }
    }
}

#[cfg(test)]
mod documentation;
