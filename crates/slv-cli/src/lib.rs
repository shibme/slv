//! The commands.

#![forbid(unsafe_code)]

mod completion;
mod history;
mod output;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::{ArgAction, Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueHint};
use completion::Shell;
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
    /// Manage what SLV keeps on this computer
    #[command(aliases = ["systems"])]
    System {
        #[command(subcommand)]
        command: SystemCommands,
    },
    /// Manage environments: the people and machines that can read vaults
    #[command(aliases = ["envs", "environment", "environments"])]
    Env {
        #[command(subcommand)]
        command: EnvCommands,
    },
    /// Manage profiles, which share a list of environments with a team
    #[command(aliases = ["profiles"])]
    Profile {
        #[command(subcommand)]
        command: ProfileCommands,
    },
    /// Manage vaults and the secrets in them
    //
    // In the help of its commands, `--vault` comes before their own options, because of the order
    // that they begin with. In `slv env new`, it is the other way around.
    #[command(aliases = ["v", "vaults", "secret", "secrets"])]
    Vault {
        /// The vault: a file such as app.slv.yaml, or a web address if you only read
        #[arg(
            short = 'v',
            long = "vault",
            value_name = "FILE",
            value_hint = ValueHint::FilePath,
            global = true
        )]
        vault: Option<String>,
        #[command(subcommand)]
        command: Option<VaultCommands>,
    },
    /// Print a script for your shell that completes commands with Tab
    #[command(name = "completion")]
    Completion {
        #[arg(value_enum)]
        shell: Shell,
        /// Only suggest names, without explanations
        #[arg(long = "no-descriptions")]
        no_descriptions: bool,
    },
    /// Open the terminal interface
    #[command(visible_aliases = ["ui", "interactive", "menu", "dashboard"])]
    Tui,
    /// Open the web interface for the vaults in this folder, only on this computer
    Web {
        /// Use this port. Without it, SLV takes a new one every time
        #[arg(short = 'p', long = "port", value_name = "PORT")]
        port: Option<u16>,
        /// Only show the link, and don't open a browser
        #[arg(long = "no-open")]
        no_open: bool,
        /// End the connection after this time without use
        #[arg(long = "timeout", value_name = "TIME", default_value = "15m", value_parser = parse_timeout)]
        timeout: Duration,
    },
}

#[derive(Debug, Subcommand)]
enum SystemCommands {
    /// Delete everything that SLV keeps on this computer, but no vaults
    #[command(aliases = ["purge", "prune", "clean", "clear"])]
    Reset {
        /// Don't ask, unless an environment is registered
        #[arg(short = 'y', long = "yes")]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum EnvCommands {
    /// Create a new environment
    New(EnvNew),
    /// Add an environment to the active profile, or change it
    #[command(aliases = ["put"])]
    Add {
        /// Definition of the environment, which starts with SLV_EDS_, required
        #[arg(
            short = 'e',
            long = "env-def",
            value_name = "DEFINITION",
            required = true
        )]
        env_def: String,
        /// Make it the root environment, which gets access to every new vault
        #[arg(long = "root")]
        root: bool,
    },
    /// List the environments of the active profile
    #[command(name = "ls", aliases = ["list", "search", "find", "get"])]
    List {
        /// Only those with this word in their name, email or tags
        #[arg(
            short = 's',
            long = "env-search",
            value_name = "WORD",
            value_delimiter = ','
        )]
        env_search: Vec<String>,
        /// Show the definitions as well
        #[arg(long = "show-env-def")]
        show_env_def: bool,
    },
    /// Remove environments from the active profile
    #[command(name = "rm", aliases = ["remove", "delete", "del"])]
    LsRemove {
        /// Those with this word in their name, email or tags. Can be used more than once
        #[arg(
            short = 's',
            long = "env-search",
            value_name = "WORD",
            value_delimiter = ','
        )]
        env_search: Vec<String>,
        /// The one with this public key. Can be used more than once
        #[arg(
            short = 'k',
            long = "env-pubkey",
            value_name = "KEY",
            value_delimiter = ','
        )]
        env_pubkey: Vec<String>,
        /// Your own environment on this computer
        #[arg(long = "env-self")]
        env_self: bool,
        /// The environment of the current Kubernetes cluster
        #[arg(long = "env-k8s")]
        env_k8s: bool,
    },
    /// Use an existing environment on this computer
    #[command(
        aliases = ["self-set", "register-self", "self-register", "register"],
        name = "set-self"
    )]
    SetSelf {
        /// Its definition, which starts with SLV_EDS_, required. SLV asks for the secret binding
        #[arg(
            short = 'e',
            long = "env-def",
            value_name = "DEFINITION",
            required = true
        )]
        env_def: String,
    },
    /// Show one environment
    #[command(aliases = ["describe", "view", "display"])]
    Show {
        /// Show what is in this definition, which starts with SLV_EDS_
        #[arg(short = 'e', long = "env-def", value_name = "DEFINITION")]
        env_def: Option<String>,
        #[command(subcommand)]
        sub: Option<EnvShowSub>,
    },
}

#[derive(Debug, Subcommand)]
enum EnvShowSub {
    /// The root environment of the active profile
    Root,
    /// Your own environment on this computer
    #[command(name = "self", aliases = ["me"])]
    SelfEnv,
    /// The environment of the current Kubernetes cluster
    #[command(aliases = ["k8s-cluster"], name = "k8s")]
    K8s {
        /// Prefer its quantum-safe key. This is the default, and -q=false turns it off
        #[arg(short = 'q', long = "quantum-safe", num_args = 0..=1, require_equals = true, default_missing_value = "true", value_name = "BOOL", value_parser = parse_bool)]
        quantum_safe: Option<bool>,
        /// Prefer its classic key
        #[arg(long = "ecc")]
        ecc: bool,
    },
}

#[derive(Debug, Args)]
#[command(next_display_order = 20)]
struct EnvNew {
    /// Use a quantum-safe key. This is the default, and -q=false turns it off
    #[arg(short = 'q', long = "quantum-safe", num_args = 0..=1, require_equals = true, default_missing_value = "true", value_name = "BOOL", value_parser = parse_bool, global = true)]
    quantum_safe: Option<bool>,
    /// Use a classic key instead of a quantum-safe one
    #[arg(long = "ecc", global = true)]
    ecc: bool,
    #[command(subcommand)]
    sub: EnvNewSub,
}

#[derive(Debug, Subcommand)]
enum EnvNewSub {
    /// Create an environment for a machine, such as a pipeline or a cluster
    Service(EnvNewService),
    /// Create your own environment on this computer, protected by a password
    #[command(aliases = ["user", "usr", "u"], name = "self")]
    User(EnvNewUser),
}

#[derive(Debug, Args)]
#[command(next_display_order = 10)]
struct EnvNewService {
    /// Name of the environment, required
    #[arg(
        short = 'n',
        long = "name",
        default_value = "",
        hide_default_value = true,
        global = true
    )]
    name: String,
    /// Email, for example of the team
    #[arg(
        short = 'e',
        long = "email",
        default_value = "",
        hide_default_value = true,
        global = true
    )]
    email: String,
    /// A tag, to find the environment. Can be used more than once
    #[arg(
        short = 't',
        long = "tags",
        value_name = "TAG",
        value_delimiter = ',',
        global = true
    )]
    tags: Vec<String>,
    /// Also add it to the active profile
    #[arg(long = "add", global = true)]
    add: bool,
    #[command(subcommand)]
    sub: EnvNewServiceSub,
}

#[derive(Debug, Subcommand)]
enum EnvNewServiceSub {
    /// Show the secret key, and leave it to you to keep it safe
    #[command(aliases = ["self-managed", "unmanaged"])]
    Direct,
    /// Lock the secret key with AWS KMS
    Aws {
        /// ARN of the key in AWS KMS, required
        #[arg(long = "arn", required = true)]
        arn: String,
        /// Its public key, as a file or text, to work without access to AWS
        #[arg(
            long = "rsa-pubkey",
            value_name = "KEY",
            value_hint = ValueHint::FilePath,
            allow_hyphen_values = true
        )]
        rsa_pubkey: Option<String>,
    },
    /// Lock the secret key with Google Cloud KMS
    Gcp {
        /// Resource name of the key in Google Cloud KMS, required
        #[arg(long = "resource-name", value_name = "NAME", required = true)]
        resource_name: String,
        /// Its public key, as a file or text, to work without access to Google Cloud
        #[arg(
            long = "rsa-pubkey",
            value_name = "KEY",
            value_hint = ValueHint::FilePath,
            allow_hyphen_values = true
        )]
        rsa_pubkey: Option<String>,
    },
    /// Lock the secret key with Azure Key Vault
    Azure {
        /// Address of the key vault, such as https://team.vault.azure.net/, required
        #[arg(long = "vault-url", value_name = "URL", required = true)]
        vault_url: String,
        /// Name of the key, required
        #[arg(long = "key-name", value_name = "NAME", required = true)]
        key_name: String,
        /// Version of the key. Without it, the latest
        #[arg(long = "key-version", value_name = "VERSION")]
        key_version: Option<String>,
        /// Its public key, as a file or text, to work without access to Azure
        #[arg(
            long = "rsa-pubkey",
            value_name = "KEY",
            value_hint = ValueHint::FilePath,
            allow_hyphen_values = true
        )]
        rsa_pubkey: Option<String>,
    },
}

#[derive(Debug, Args)]
struct EnvNewUser {
    /// Name of the environment, usually your own, required
    #[arg(short = 'n', long = "name", required = true)]
    name: String,
    /// Your email
    #[arg(
        short = 'e',
        long = "email",
        default_value = "",
        hide_default_value = true
    )]
    email: String,
    /// A tag, to find the environment. Can be used more than once
    #[arg(short = 't', long = "tags", value_name = "TAG", value_delimiter = ',')]
    tags: Vec<String>,
    /// Also add it to the active profile, without its binding
    #[arg(long = "add")]
    add: bool,
}

#[derive(Debug, Subcommand)]
enum ProfileCommands {
    /// Connect to a profile
    #[command(aliases = ["setup"])]
    New {
        #[command(subcommand)]
        sub: ProfileNewSub,
    },
    /// Use a profile from now on
    #[command(aliases = ["active", "set-active", "current", "default", "set"], name = "activate")]
    Activate {
        /// Name of the profile, required
        #[arg(short = 'n', long = "name", required = true)]
        name: String,
    },
    /// List the profiles on this computer
    #[command(aliases = ["ls"])]
    List,
    /// Update the copy of the active profile now
    #[command(aliases = ["pull"])]
    Sync,
    /// Remove the copy of a profile from this computer
    #[command(name = "rm", aliases = ["remove", "del", "delete"])]
    Delete {
        /// Name of a profile that is not active, required
        #[arg(short = 'n', long = "name", required = true)]
        name: String,
    },
}

#[derive(Debug, Subcommand)]
enum ProfileNewSub {
    /// Connect to a profile in a Git repository
    Git {
        /// Name of the profile on this computer, required
        #[arg(short = 'n', long = "name", required = true)]
        name: String,
        /// Never push changes
        #[arg(long = "read-only")]
        read_only: bool,
        /// How old the copy may get, such as 30m or 24h
        #[arg(long = "sync-interval", value_name = "TIME", default_value = "1h0m0s")]
        sync_interval: String,
        /// Address of the repository, which ends with .git, required
        #[arg(long = "repo", value_name = "ADDRESS", required = true)]
        repo: String,
        /// Branch. Without it, that of the repository
        #[arg(long = "branch", value_name = "NAME")]
        branch: Option<String>,
        /// Email for changes. Without it, that of your Git settings
        #[arg(long = "committer-email", value_name = "EMAIL")]
        committer_email: Option<String>,
        /// Name for changes. Without it, that of your Git settings
        #[arg(long = "committer-name", value_name = "NAME")]
        committer_name: Option<String>,
        /// Username for HTTPS, always together with --token
        #[arg(long = "username", value_name = "NAME")]
        username: Option<String>,
        /// Token or password for HTTPS
        #[arg(long = "token", allow_hyphen_values = true)]
        token: Option<String>,
        /// Private key for SSH, without a passphrase. Without it, your SSH agent
        #[arg(
            long = "ssh-key",
            value_name = "FILE",
            value_hint = ValueHint::FilePath,
            allow_hyphen_values = true
        )]
        ssh_key: Option<String>,
        /// Send the username and the token even if the connection has no encryption
        #[arg(long = "allow-http")]
        allow_http: bool,
    },
    /// Connect to a profile on a web server
    Http {
        /// Name of the profile on this computer, required
        #[arg(short = 'n', long = "name", required = true)]
        name: String,
        /// Such a profile is always read-only
        #[arg(long = "read-only")]
        read_only: bool,
        /// How old the copy may get, such as 30m or 24h
        #[arg(long = "sync-interval", value_name = "TIME", default_value = "1h0m0s")]
        sync_interval: String,
        /// Address of the folder with environments.yaml, required
        #[arg(long = "url", required = true)]
        url: String,
        /// Header for signing in, such as 'Authorization: Bearer <token>'
        #[arg(
            long = "auth-header",
            value_name = "HEADER",
            allow_hyphen_values = true
        )]
        auth_header: Option<String>,
        /// Send the header even if the connection has no encryption
        #[arg(long = "allow-http")]
        allow_http: bool,
    },
}

#[derive(Debug, Args)]
#[command(next_display_order = 1)]
struct VaultListArgs {
    /// Where to look. Without it, the current folder
    #[arg(short = 'd', long = "dir", value_name = "FOLDER", value_hint = ValueHint::DirPath)]
    dir: Option<String>,
    /// Also look in all folders below
    #[arg(short = 'r', long = "recursive")]
    recursive: bool,
    /// Show names, and how many secrets and readers there are
    #[arg(short = 'l', long = "details")]
    details: bool,
}

#[derive(Debug, Subcommand)]
enum VaultCommands {
    /// Find vaults
    #[command(aliases = ["ls", "find", "search"])]
    List(VaultListArgs),
    /// Create a vault
    #[command(aliases = ["create"], next_display_order = 1)]
    New {
        /// The environment with this public key can read it. Can be used more than once
        #[arg(
            short = 'k',
            long = "env-pubkey",
            value_name = "KEY",
            value_delimiter = ','
        )]
        env_pubkey: Vec<String>,
        /// Environments with this word in their name, email or tags can read it
        #[arg(
            short = 's',
            long = "env-search",
            value_name = "WORD",
            value_delimiter = ','
        )]
        env_search: Vec<String>,
        /// You can read it, with your own environment on this computer
        #[arg(long = "env-self")]
        env_self: bool,
        /// The current Kubernetes cluster can read it
        #[arg(long = "env-k8s")]
        env_k8s: bool,
        /// Name of the vault. Without it, that of the file
        #[arg(long = "name")]
        name: Option<String>,
        /// Namespace for Kubernetes
        #[arg(long = "k8s-namespace", value_name = "NAMESPACE")]
        k8s_namespace: Option<String>,
        /// Store a fingerprint of each value, which shows when it changes. Not recommended, because
        /// it also helps to guess the value
        #[arg(long = "hash")]
        hash: bool,
        /// Use a quantum-safe key. This is the default, and -q=false turns it off
        #[arg(short = 'q', long = "quantum-safe", num_args = 0..=1, require_equals = true, default_missing_value = "true", value_name = "BOOL", value_parser = parse_bool)]
        quantum_safe: Option<bool>,
        /// Use a classic key instead of a quantum-safe one
        #[arg(long = "ecc")]
        ecc: bool,
    },
    /// Change the name, or prepare a vault for Kubernetes
    #[command(next_display_order = 1)]
    Update {
        /// New name of the vault
        #[arg(long = "name")]
        name: Option<String>,
        /// Namespace for Kubernetes
        #[arg(long = "k8s-namespace", value_name = "NAMESPACE")]
        k8s_namespace: Option<String>,
        /// Take over a Kubernetes secret from a .yaml, .yml or .json file, or - for the input
        #[arg(long = "k8s-secret", value_name = "FILE", value_hint = ValueHint::FilePath)]
        k8s_secret: Option<String>,
        /// Type of the Kubernetes secret, such as kubernetes.io/tls
        #[arg(long = "k8s-secret-type", value_name = "TYPE")]
        k8s_secret_type: Option<String>,
    },
    /// Add, change or import secrets
    #[command(aliases = ["add", "set", "load", "import"], next_display_order = 1)]
    Put {
        /// Name of the secret
        #[arg(short = 'n', long = "name")]
        name: Option<String>,
        /// Its value, or - to read it from the input. Without it, SLV asks
        #[arg(long = "value", allow_hyphen_values = true)]
        value: Option<String>,
        /// The former name of --value
        #[arg(long = "secret", hide = true, allow_hyphen_values = true)]
        secret: Option<String>,
        /// Import a YAML, JSON or .env file
        #[arg(long = "file", value_hint = ValueHint::FilePath)]
        file: Option<String>,
        /// Store the value without encryption. Doesn't apply to --file
        #[arg(long = "plaintext")]
        plaintext: bool,
        /// Replace existing values without asking
        #[arg(long = "force")]
        force: bool,
    },
    /// Read one secret or all of them
    #[command(aliases = ["show", "view", "read", "export", "dump"], next_display_order = 1)]
    Get {
        /// Only the secret with this name
        #[arg(short = 'n', long = "name")]
        name: Option<String>,
        /// Encode the values as Base64
        #[arg(long = "base64")]
        base64: bool,
        /// Add the time of encryption, and what is plain text. Only for json and yaml
        #[arg(long = "with-metadata")]
        with_metadata: bool,
        /// json, yaml or envar
        #[arg(long = "format")]
        format: Option<String>,
        /// The values as they were at this commit, tag or branch of the Git repository
        #[arg(long = "commit", value_name = "COMMIT")]
        commit: Option<String>,
    },
    /// Show who has changed what and when, from the Git repository of the vault
    #[command(aliases = ["log"], next_display_order = 1)]
    History {
        /// Only the secret with this name
        #[arg(short = 'n', long = "name")]
        name: Option<String>,
        /// Print it for scripts
        #[arg(long = "format", value_enum)]
        format: Option<history::Format>,
    },
    /// Bring secrets back as they were at a commit
    #[command(next_display_order = 1)]
    Restore {
        /// Name of a secret, required. Can be used more than once
        #[arg(short = 'n', long = "name", value_name = "NAME", required = true)]
        names: Vec<String>,
        /// The commit, tag or branch that has the value, required
        #[arg(long = "commit", value_name = "COMMIT", required = true)]
        commit: String,
        /// Replace existing values without asking
        #[arg(long = "force")]
        force: bool,
    },
    /// Run a program with the secrets as environment variables
    #[command(aliases = ["shell", "session", "venv", "virtualenv"], next_display_order = 1)]
    Run {
        /// Put this in front of every name
        #[arg(long = "prefix", value_name = "TEXT")]
        prefix: Option<String>,
        /// The program and its options as one text, which is split at spaces
        #[arg(short = 'c', long = "command", value_hint = ValueHint::CommandString)]
        command: Option<String>,
        /// The program and its options, best after --. Without it, your shell
        #[arg(
            trailing_var_arg = true,
            value_name = "PROGRAM",
            value_hint = ValueHint::CommandWithArguments
        )]
        args: Vec<String>,
    },
    /// Remove secrets
    #[command(name = "rm", aliases = ["del", "remove", "delete", "destroy", "erase"], next_display_order = 1)]
    Delete {
        /// Name of a secret, required. Can be used more than once
        #[arg(short = 'n', long = "name", value_name = "NAME", required = true)]
        names: Vec<String>,
    },
    /// Move values from a file into the vault, and leave references
    #[command(aliases = ["reference"], next_display_order = 1)]
    Ref {
        /// The file to change, required
        #[arg(long = "file", value_hint = ValueHint::FilePath, required = true)]
        file: String,
        /// First part of the names, or the name for a file that moves into the vault as a whole
        #[arg(short = 'n', long = "name")]
        name: Option<String>,
        /// Only show the result
        #[arg(long = "preview")]
        preview: bool,
        /// Replace secrets with the same name. Without it, the new ones get a number
        #[arg(long = "force")]
        force: bool,
    },
    /// Replace the references in a file with the values
    #[command(next_display_order = 1)]
    Deref {
        /// The file to change, required
        #[arg(long = "file", value_hint = ValueHint::FilePath, required = true)]
        file: String,
        /// Only show the result
        #[arg(long = "preview")]
        preview: bool,
    },
    /// Change who can read a vault
    #[command(aliases = ["rights", "privilege", "permission", "permissions"], next_display_order = 1)]
    Access {
        /// The environment with this public key. Can be used more than once
        #[arg(
            short = 'k',
            long = "env-pubkey",
            value_name = "KEY",
            value_delimiter = ',',
            global = true
        )]
        env_pubkey: Vec<String>,
        /// Environments with this word in their name, email or tags. Can be used more than once
        #[arg(
            short = 's',
            long = "env-search",
            value_name = "WORD",
            value_delimiter = ',',
            global = true
        )]
        env_search: Vec<String>,
        /// Your own environment on this computer
        #[arg(long = "env-self", global = true)]
        env_self: bool,
        /// The environment of the current Kubernetes cluster
        #[arg(long = "env-k8s", global = true)]
        env_k8s: bool,
        /// Use a quantum-safe key: with rm for the vault, with --env-k8s that of the cluster. This
        /// is the default, and -q=false turns it off
        #[arg(short = 'q', long = "quantum-safe", num_args = 0..=1, require_equals = true, default_missing_value = "true", value_name = "BOOL", value_parser = parse_bool, global = true)]
        quantum_safe: Option<bool>,
        /// Use a classic key there instead
        #[arg(long = "ecc", global = true)]
        ecc: bool,
        #[command(subcommand)]
        sub: Option<VaultAccessSub>,
    },
}

#[derive(Debug, Subcommand)]
enum VaultAccessSub {
    /// Give access to environments
    #[command(aliases = ["allow", "add", "share"])]
    Grant,
    /// Take the access away from environments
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
        config::os_name(),
        config::arch_name(),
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

/// The words that every version so far takes for yes and no.
fn parse_bool(text: &str) -> Result<bool, String> {
    match text {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Ok(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Ok(false),
        _ => Err("use true or false".to_string()),
    }
}

fn parse_timeout(text: &str) -> Result<Duration, String> {
    let timeout = profiles::parse_duration(text)?;
    let a_day = Duration::from_secs(24 * 60 * 60);
    match (Duration::from_secs(10)..=a_day).contains(&timeout) {
        true => Ok(timeout),
        false => Err("use a time between 10s and 24h, such as 30m".to_string()),
    }
}

/// Reads the options in every way that scripts use from the first versions on: `--force=true` is
/// `--force`, and an option that comes twice has its last value.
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
        Commands::Completion {
            shell,
            no_descriptions,
        } => {
            write_out(completion::script(shell, !no_descriptions).as_bytes());
            Ok(())
        }
        Commands::Tui => slv_tui::run().map_err(|e| e.to_string()),
        Commands::Web {
            port,
            no_open,
            timeout,
        } => slv_web::run(slv_web::Options {
            port,
            opens_browser: !no_open,
            idle: timeout,
        }),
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
    profiles::parse_duration(value)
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
            commit,
        } => {
            let vault_file = require_vault(&vault_flag)?;
            let mut vault = match commit {
                Some(commit) => history::open_at(&vault_file, &commit, name.as_deref())?,
                None => Vault::open(&vault_file).map_err(|e| e.to_string())?,
            };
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
        VaultCommands::History { name, format } => {
            history::show(&require_vault(&vault_flag)?, name.as_deref(), format)
        }
        VaultCommands::Restore {
            names,
            commit,
            force,
        } => history::restore(&require_vault(&vault_flag)?, &names, &commit, force),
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
    if let Some(answer) = completion::answer(std::env::args_os().skip(1)) {
        write_out(answer.as_bytes());
        return 0;
    }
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
