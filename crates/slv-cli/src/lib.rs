//! The commands.

#![forbid(unsafe_code)]

mod completion;
mod failure;
mod history;
mod output;
mod show;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::error::{ContextKind, ContextValue};
use clap::{ArgAction, Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueHint};
use completion::Shell;
use failure::Failure;
use output::{
    DataFormat, all, colors_enabled, count, done, list, note, one_line, print_failure, print_file,
    print_value, print_warning, printable, say, write_error, write_out,
};
use show::{Cluster, EnvDetails};
use slv_core::commons;
use slv_core::config;
use slv_core::crypto::{PublicKey, shorten_key};
use slv_core::environments::{self, Environment, EnvironmentError};
use slv_core::envproviders::{self, ProviderError, SecretBinding};
use slv_core::export::{self, Entry, Format};
use slv_core::helpers;
use slv_core::history::Names;
use slv_core::input;
use slv_core::notices;
use slv_core::profiles::{self, Change, Profile, ProfileError, Proposal};
use slv_core::session;
use slv_core::settings::Action;
use slv_core::vaults::{Vault, VaultError, is_vault_file_name};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::ErrorKind;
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
    /// Only show results, questions and problems, but not what was done
    #[arg(long = "quiet", global = true, display_order = 900)]
    pub quiet: bool,
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Show version information
    Version {
        /// Print it for scripts
        #[arg(long = "format", value_enum, ignore_case = true)]
        format: Option<DataFormat>,
    },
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
        /// Print what is in the vault for scripts, without the values. This takes no key
        #[arg(long = "format", value_enum, ignore_case = true)]
        format: Option<DataFormat>,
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
        /// Put the change on a branch of its own, so that others can review it first
        #[arg(long = "propose")]
        propose: bool,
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
        /// Show the whole keys and the definitions as well
        #[arg(long = "show-env-def")]
        show_env_def: bool,
        /// Print them for scripts
        #[arg(long = "format", value_enum, ignore_case = true)]
        format: Option<DataFormat>,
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
        /// Put the change on a branch of its own, so that others can review it first
        #[arg(long = "propose")]
        propose: bool,
        /// Don't ask
        #[arg(short = 'y', long = "yes")]
        yes: bool,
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
        /// Print it for scripts
        #[arg(long = "format", value_enum, ignore_case = true)]
        format: Option<DataFormat>,
    },
    /// Show one environment
    #[command(aliases = ["describe", "view", "display"])]
    Show {
        /// Show what is in this definition, which starts with SLV_EDS_
        #[arg(short = 'e', long = "env-def", value_name = "DEFINITION")]
        env_def: Option<String>,
        /// Print it for scripts
        #[arg(long = "format", value_enum, ignore_case = true, global = true)]
        format: Option<DataFormat>,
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
    /// Print it for scripts
    #[arg(long = "format", value_enum, ignore_case = true, global = true)]
    format: Option<DataFormat>,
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
    /// The same on a branch of its own, so that others can review it first
    #[arg(long = "propose", global = true)]
    propose: bool,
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
    /// The same on a branch of its own, so that others can review it first
    #[arg(long = "propose")]
    propose: bool,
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
    List {
        /// Print them for scripts, along with their addresses
        #[arg(long = "format", value_enum, ignore_case = true)]
        format: Option<DataFormat>,
    },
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
    /// Show names, and how many values and readers there are
    #[arg(short = 'l', long = "details")]
    details: bool,
    /// Print what is in them for scripts, without the values. This takes no key
    #[arg(long = "format", value_enum, ignore_case = true)]
    format: Option<DataFormat>,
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
        #[arg(long = "format", value_enum, ignore_case = true)]
        format: Option<DataFormat>,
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
        sub: VaultAccessSub,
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

fn bool_flag(value: Option<bool>) -> bool {
    value.unwrap_or(true)
}

/// Notices go where they don't mix with the output that a script reads.
fn show_notices() {
    for notice in notices::take() {
        print_warning(&notice);
    }
}

/// Asks before something is replaced or deleted. If nobody can answer, a script has to learn that
/// nothing has happened, and how it could.
fn confirm(question: &str, otherwise: Failure) -> Result<(), Failure> {
    check_answer(input::confirm(&printable(question)), otherwise)
}

/// The same for what nobody can undo, so a single key is not enough.
fn confirm_with_yes(question: &str, otherwise: Failure) -> Result<(), Failure> {
    check_answer(input::confirm_with_yes(&printable(question)), otherwise)
}

fn check_answer(answer: Result<bool, String>, otherwise: Failure) -> Result<(), Failure> {
    match answer {
        Ok(true) => Ok(()),
        _ if !input::is_interactive() => Err(otherwise),
        _ => Err(Failure::declined("Nothing was changed.")),
    }
}

/// Asks for a text that stays hidden, or says how to pass it if there is nobody to ask.
fn ask_for(what: &str, otherwise: &str) -> Result<Vec<u8>, Failure> {
    let answer = input::get_multi_line_hidden_input(&printable(what));
    answer.map_err(|error| {
        let advice = match error == input::NO_TERMINAL {
            true => otherwise,
            false => "",
        };
        Failure::from(error).with_advice(advice)
    })
}

fn read_file(file: &str) -> Result<Vec<u8>, Failure> {
    check_file(file)?;
    std::fs::read(file).map_err(|error| format!("{file}: {error}").into())
}

fn check_file(file: &str) -> Result<(), Failure> {
    match Path::new(file).exists() {
        true => Ok(()),
        false => Err(Failure::not_found(format!("there is no file {file}"))),
    }
}

/// The vault behind `-v`, which has to be there.
fn required(vault: Option<String>) -> Result<String, Failure> {
    vault.filter(|file| !file.is_empty()).ok_or_else(|| {
        Failure::wrong_use("this command needs a vault")
            .with_advice("Name it with -v, such as -v shop.slv.yaml.")
    })
}

fn open_vault(file: &str) -> Result<Vault, Failure> {
    Vault::open(file).map_err(|error| explain(error, file))
}

/// Says which vault has the problem.
fn explain(error: VaultError, file: &str) -> Failure {
    match error {
        VaultError::NotFound => {
            let mut files = [".slv.yaml", ".slv.yml", ".slv"].map(|end| format!("{file}{end}"));
            let meant = files.iter_mut().find(|file| Path::new(file).is_file());
            let advice = match meant {
                Some(file) => format!("Did you mean {file}?"),
                None => "`slv vault list -r` shows those in this folder and below.".to_string(),
            };
            Failure::not_found(format!("there is no vault {file}")).with_advice(advice)
        }
        VaultError::NotFoundAt(commit) => {
            Failure::not_found(format!("there was no vault {file} at {commit}"))
        }
        VaultError::Exists => format!("{file} exists already").into(),
        VaultError::PublicKeyNotFound => format!("{file} is not a vault").into(),
        VaultError::Message(text) => format!("{file}: {text}").into(),
        error => error.into(),
    }
}

fn unlock_vault(vault: &mut Vault) -> Result<(), Failure> {
    if vault.is_locked() {
        vault.unlock(&session::get_secret_key()?)?;
    }
    Ok(())
}

/// A vault that is about to change. Nobody should answer questions first, just to learn then that
/// this isn't possible.
fn open_to_change(file: &str) -> Result<Vault, Failure> {
    let vault = open_vault(file)?;
    match vault.is_writable() {
        true => Ok(vault),
        false => Err(VaultError::NotWritable.into()),
    }
}

/// Says which of these secrets aren't there.
fn missing_secrets(names: &[impl AsRef<str>], place: &str) -> Failure {
    let what = match names.len() {
        1 => "is no secret",
        _ => "are no secrets",
    };
    Failure::not_found(format!("there {what} {} in {place}", list(names)))
}

/// The environments that somebody has named with the options of a command.
fn find_public_keys(
    pubkeys: &[String],
    words: &[String],
    is_self: bool,
    is_cluster: bool,
    quantum_safe: bool,
) -> Result<Vec<PublicKey>, Failure> {
    let mut keys = Vec::new();
    for key in pubkeys {
        keys.push(PublicKey::from_string(key).map_err(|error| {
            let advice = "It starts with SLV_EPK_, and `slv env show self` shows your own.";
            Failure::wrong_use(format!("--env-pubkey: {error}")).with_advice(advice)
        })?);
    }
    let mut words = words.iter().filter(|word| !word.is_empty()).peekable();
    if words.peek().is_some() {
        let profile = profiles::get_active_profile()?;
        let envs = profile.list_envs()?;
        for word in words {
            let found: Vec<_> = envs.iter().filter(|env| env.search(word)).collect();
            if found.is_empty() {
                let text = format!(
                    "no environment of the profile {} fits {word:?}",
                    profile.name()
                );
                let advice = "`slv env ls` shows them, and `slv profile sync` gets the newest.";
                return Err(Failure::not_found(text).with_advice(advice));
            }
            for env in found {
                keys.push(env.get_public_key()?);
            }
        }
    }
    if is_self {
        keys.push(own_environment()?.get_public_key()?);
    }
    if is_cluster {
        let key = session::get_cluster_public_key(quantum_safe)?;
        keys.push(PublicKey::from_string(&key)?);
    }
    match keys.is_empty() {
        true => Err(Failure::wrong_use("this command needs an environment")
            .with_advice("Name it with -s, -k, --env-self or --env-k8s.")),
        false => Ok(keys),
    }
}

/// Everybody who gets access to a vault that these `readers` can open already: whom the user has
/// named, if the team has nothing against it, and the root environment of the profile along with
/// them.
fn new_readers(
    readers: &[PublicKey],
    mut named: Vec<PublicKey>,
) -> Result<Vec<PublicKey>, Failure> {
    let root = profiles::get_active_root()
        .map_err(|error| format!("the root environment can't be read: {error}"))?;
    profiles::check_new_readers(readers, &named)?;
    if let Some(root) = root {
        named.push(root.get_public_key()?);
    }
    Ok(named)
}

/// What people call these environments.
fn names_of(readers: &[PublicKey]) -> String {
    let known = Names::of(readers.to_vec());
    let mut names: Vec<String> = Vec::new();
    for name in readers.iter().map(|reader| known.name_of(reader)) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    list(&names)
}

fn name_of(env: &Environment) -> String {
    match env.name.is_empty() {
        true => shorten_key(&env.public_key),
        false => env.name.clone(),
    }
}

fn own_environment() -> Result<Environment, Failure> {
    Environment::get_self().ok_or_else(|| {
        Failure::not_found("this computer has no environment of its own")
            .with_advice("Create one with `slv env new self`.")
    })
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

/// Whoever has forgotten a part of the command gets to know what it can be, but not every other name
/// that it ever had.
fn without_aliases(mut error: clap::Error) -> clap::Error {
    if let Some(ContextValue::String(words)) = error.get(ContextKind::InvalidSubcommand)
        && error.get(ContextKind::ValidSubcommand).is_some()
    {
        let mut command = Cli::command();
        for word in words.split(' ').skip(1) {
            command = command.find_subcommand(word).cloned().unwrap_or(command);
        }
        let names = command.get_subcommands().map(|sub| sub.get_name().into());
        let names = ContextValue::Strings(names.collect());
        error.insert(ContextKind::ValidSubcommand, names);
    }
    error
}

/// Returns the exit code, which only differs from 0 if another program has it.
fn run_command(cli: Cli) -> Result<i32, Failure> {
    if cli.version {
        show::version(None)?;
        return Ok(0);
    }
    let Some(command) = cli.command else {
        let help = Cli::command().render_help();
        let help = match colors_enabled(&std::io::stdout()) {
            true => help.ansi().to_string(),
            false => help.to_string(),
        };
        write_out(help.as_bytes());
        return Ok(0);
    };
    match command {
        Commands::Version { format } => show::version(format)?,
        Commands::Completion {
            shell,
            no_descriptions,
        } => write_out(completion::script(shell, !no_descriptions).as_bytes()),
        Commands::Tui => slv_tui::run().map_err(|error| error.to_string())?,
        Commands::Web {
            port,
            no_open,
            timeout,
        } => slv_web::run(slv_web::Options {
            port,
            opens_browser: !no_open,
            idle: timeout,
        })?,
        Commands::System {
            command: SystemCommands::Reset { yes },
        } => reset(yes)?,
        Commands::Env { command } => handle_env(command)?,
        Commands::Profile { command } => handle_profile(command)?,
        Commands::Vault {
            vault,
            format,
            command,
        } => match command {
            None => show_vault(&required(vault)?, format)?,
            Some(_) if format.is_some() => {
                let advice = "For example: slv vault get -v shop.slv.yaml --format json";
                let failure = Failure::wrong_use("--format belongs behind the command");
                return Err(failure.with_advice(advice));
            }
            Some(VaultCommands::Run {
                prefix,
                command,
                args,
            }) => return run_program(vault, prefix, command, args),
            Some(command) => handle_vault(vault, command)?,
        },
    }
    Ok(0)
}

fn reset(yes: bool) -> Result<(), Failure> {
    let own = Environment::get_self();
    let what = match &own {
        Some(env) => format!("your environment {} and all profiles", name_of(env)),
        None => "all profiles".to_string(),
    };
    let question = format!("This deletes {what} on this computer.");
    let otherwise =
        Failure::from("nothing was deleted, because nobody has confirmed it".to_string());
    if let Some(env) = &own {
        show_for_the_last_time(env)?;
        confirm_with_yes(&question, otherwise.with_advice("Run this in a terminal."))?;
    } else if !yes {
        let advice = "Run this in a terminal, or add --yes.";
        confirm_with_yes(&question, otherwise.with_advice(advice))?;
    }
    config::reset_app_data_dir()?;
    done!("Deleted {what} on this computer");
    if own.is_some() {
        note!(
            "If you have saved your password in the keychain, it is still there, under the name slv."
        );
    }
    Ok(())
}

/// Before the own environment goes away, there is a last chance to keep what brings it back.
fn show_for_the_last_time(env: &Environment) -> Result<(), Failure> {
    write_error(&own_details(env)?.to_text());
    write_error(
        "Only this secret binding, together with your password, can bring the environment back.",
    );
    Ok(())
}

/// The own environment has its binding in a line of its own. The definition is for others.
fn own_details(env: &Environment) -> Result<EnvDetails, Failure> {
    Ok(EnvDetails::of(env).with_definition(env.to_def_str(true)?))
}

fn confirm_other_self(own: &Environment) -> Result<(), Failure> {
    show_for_the_last_time(own)?;
    let name = name_of(own);
    let otherwise =
        format!("the environment {name} was not replaced, because nobody has confirmed it");
    confirm_with_yes(
        &format!("The new environment takes the place of {name} on this computer."),
        Failure::from(otherwise).with_advice("Run this in a terminal."),
    )
}

fn handle_env(command: EnvCommands) -> Result<(), Failure> {
    match command {
        EnvCommands::New(new) => {
            let pq = bool_flag(new.quantum_safe) && !new.ecc;
            match new.sub {
                EnvNewSub::Service(service) => create_service_env(service, pq, new.format),
                EnvNewSub::User(user) => create_own_env(user, pq, new.format),
            }
        }
        EnvCommands::Add {
            env_def,
            root,
            propose,
        } => {
            let env = Environment::from_def_str(&env_def)?;
            let mut profile = profile_to_change()?;
            let name = name_of(&env);
            let known = profile.list_known_envs().unwrap_or_default();
            let is_known = known.iter().any(|known| known.public_key == env.public_key);
            let change = match root {
                true => Change::Root(env),
                false => Change::Put(env),
            };
            let branch = Branch::new(propose, true);
            if change_profile(&mut profile, &change, branch)?.is_done()? {
                let profile = profile.name();
                match (root, is_known) {
                    (true, _) => {
                        done!("{name} is the root environment of the profile {profile} now")
                    }
                    (_, true) => done!("Updated {name} in the profile {profile}"),
                    _ => done!("Added {name} to the profile {profile}"),
                }
            }
            Ok(())
        }
        EnvCommands::List {
            env_search,
            show_env_def,
            format,
        } => {
            let profile = profiles::get_active_profile()?;
            let mut envs = profile.list_envs()?;
            let has_envs = !envs.is_empty();
            let words: Vec<_> = env_search.iter().filter(|word| !word.is_empty()).collect();
            envs.retain(|env| words.is_empty() || words.iter().any(|word| env.search(word)));
            if envs.is_empty() && format.is_none() {
                match has_envs {
                    true => note!("No environment of the profile {} fits.", profile.name()),
                    false => note!("The profile {} has no environments yet.", profile.name()),
                }
                return Ok(());
            }
            let details = envs.iter().map(|env| {
                Ok::<_, String>(match show_env_def {
                    true => EnvDetails::of(env).with_definition(env.to_def_str(false)?),
                    false => EnvDetails::of(env),
                })
            });
            show::environments(&details.collect::<Result<Vec<_>, _>>()?, format)
        }
        EnvCommands::LsRemove {
            env_pubkey,
            env_search,
            env_self,
            env_k8s,
            propose,
            yes,
        } => {
            let mut profile = profile_to_change()?;
            let mut envs: Vec<Environment> = Vec::new();
            for key in find_public_keys(&env_pubkey, &env_search, env_self, env_k8s, true)? {
                let env = profile.get_env(&key.to_slv_string()?)?.ok_or_else(|| {
                    let name = names_of(std::slice::from_ref(&key));
                    let place = profile.name();
                    Failure::not_found(format!("{name} is not in the profile {place}"))
                })?;
                if !envs.iter().any(|known| known.public_key == env.public_key) {
                    envs.push(env);
                }
            }
            if !yes {
                // Two of them can have the same name.
                let who = envs.iter().map(|env| match env.email.is_empty() {
                    true => name_of(env),
                    false => format!("{} ({})", name_of(env), env.email),
                });
                let who: Vec<_> = who.collect();
                let question = format!("Remove {} from the profile {}?", all(&who), profile.name());
                let otherwise = "nothing was removed, because nobody has confirmed it".to_string();
                let advice = "Run this in a terminal, or add --yes.";
                confirm(&question, Failure::from(otherwise).with_advice(advice))?;
            }
            let names: Vec<_> = envs.iter().map(name_of).collect();
            let branch = Branch::new(propose, !yes);
            if change_profile(&mut profile, &Change::Remove(envs), branch)?.is_done()? {
                for name in names {
                    done!("Removed {name} from the profile {}", profile.name());
                }
            }
            note!("This doesn't change who can read a vault. `slv vault access rm` does.");
            Ok(())
        }
        EnvCommands::SetSelf { env_def, format } => {
            let mut env = Environment::from_def_str(&env_def)?;
            if env.env_type != environments::USER {
                return Err(EnvironmentError::MarkingSelfNonUserEnv.into());
            }
            if let Some(own) = Environment::get_self()
                && own.public_key != env.public_key
                && input::is_interactive()
            {
                confirm_other_self(&own)?;
            }
            if env.binding.is_empty() {
                let binding = match input::is_interactive() {
                    true => input::get_hidden_input("Secret binding (stays hidden): ")?,
                    false => input::read_buffer_from_stdin(""),
                };
                env.binding = String::from_utf8_lossy(&binding).trim().to_string();
            }
            SecretBinding::from_string(&env.binding)
                .map_err(|_| ProviderError::InvalidBindingFormat)?;
            env.set_as_self()?;
            own_details(&env)?.print(format)?;
            done!("This computer uses the environment {} now", name_of(&env));
            Ok(())
        }
        EnvCommands::Show {
            env_def,
            format,
            sub,
        } => match sub {
            None => {
                let env_def = env_def.ok_or_else(|| {
                    Failure::wrong_use("this command needs an environment")
                        .with_advice("Add root, self or k8s, or a definition with -e.")
                })?;
                let env = Environment::from_def_str(&env_def)?;
                EnvDetails::of(&env).with_definition(env_def).print(format)
            }
            Some(EnvShowSub::Root) => {
                let profile = profiles::get_active_profile()?;
                let env = profile.get_root()?.ok_or_else(|| {
                    let name = profile.name();
                    Failure::not_found(format!("the profile {name} has no root environment"))
                        .with_advice("Add one with `slv env add --root`.")
                })?;
                let definition = env.to_def_str(false)?;
                EnvDetails::of(&env)
                    .with_definition(definition)
                    .print(format)
            }
            Some(EnvShowSub::SelfEnv) => own_details(&own_environment()?)?.print(format),
            Some(EnvShowSub::K8s { quantum_safe, ecc }) => {
                let (name, address, user) = session::get_k8s_cluster_info()?;
                let pq = bool_flag(quantum_safe) && !ecc;
                let public_key = session::get_cluster_public_key(pq)?;
                let profile = profiles::get_active_profile().ok();
                let known = profile.and_then(|profile| profile.get_env(&public_key).ok()?);
                let env = known.unwrap_or_else(|| Environment {
                    public_key,
                    ..Default::default()
                });
                let cluster = Cluster {
                    name,
                    address,
                    user,
                };
                EnvDetails::of(&env).with_cluster(cluster).print(format)
            }
        },
    }
}

fn create_service_env(
    service: EnvNewService,
    pq: bool,
    format: Option<DataFormat>,
) -> Result<(), Failure> {
    if service.name.is_empty() {
        let failure = Failure::wrong_use("the new environment needs a name");
        return Err(failure.with_advice("Give it one with -n, such as -n ci."));
    }
    let is_for_team = service.add || service.propose;
    let profile = is_for_team.then(profile_to_change).transpose()?;
    let provider = match service.sub {
        EnvNewServiceSub::Direct => None,
        EnvNewServiceSub::Aws { arn, rsa_pubkey } => Some((
            "aws",
            settings([("arn", Some(arn)), ("rsa-pubkey", rsa_pubkey)]),
        )),
        EnvNewServiceSub::Gcp {
            resource_name,
            rsa_pubkey,
        } => Some((
            "gcp",
            settings([
                ("resource-name", Some(resource_name)),
                ("rsa-pubkey", rsa_pubkey),
            ]),
        )),
        EnvNewServiceSub::Azure {
            vault_url,
            key_name,
            key_version,
            rsa_pubkey,
        } => Some((
            "azure",
            settings([
                ("vault-url", Some(vault_url)),
                ("key-name", Some(key_name)),
                ("key-version", key_version),
                ("rsa-pubkey", rsa_pubkey),
            ]),
        )),
    };
    let (mut env, secret_key) = match provider {
        None => {
            let (env, secret_key) = Environment::new(&service.name, environments::SERVICE, pq)?;
            (env, secret_key.to_slv_string())
        }
        Some((id, inputs)) => {
            let env = envproviders::new_env(id, &service.name, environments::SERVICE, &inputs, pq);
            (env?, String::new())
        }
    };
    env.set_email(&service.email);
    env.add_tags(&service.tags);
    let is_secret_shown = !secret_key.is_empty();
    // The only copy of the key must not get lost if something fails now.
    EnvDetails::of(&env)
        .with_definition(env.to_def_str(false)?)
        .with_secret_key(secret_key)
        .print(format)?;
    done!("Created the environment {}", service.name);
    if is_secret_shown {
        note!(
            "Keep the secret key in a safe place. SLV doesn't store it, so nobody can show it again."
        );
    }
    add_to_profile(profile, env, service.propose)
}

fn create_own_env(user: EnvNewUser, pq: bool, format: Option<DataFormat>) -> Result<(), Failure> {
    if let Some(own) = Environment::get_self() {
        confirm_other_self(&own)?;
    }
    let is_for_team = user.add || user.propose;
    let profile = is_for_team.then(profile_to_change).transpose()?;
    let policy = input::PasswordPolicy::default();
    let password = input::new_password_from_user(Some(&policy))?;
    let password = String::from_utf8_lossy(&password).into_owned();
    let inputs = settings([("password", Some(password))]);
    let env = envproviders::new_env("password", &user.name, environments::USER, &inputs, pq);
    let mut env = env?;
    env.set_email(&user.email);
    env.add_tags(&user.tags);
    env.set_as_self()?;
    own_details(&env)?.print(format)?;
    done!("Created your environment {} on this computer", user.name);
    note!(
        "Keep the secret binding in a safe place, such as a password manager. Without it, nobody can bring the environment back."
    );
    add_to_profile(profile, env, user.propose)
}

/// Only what somebody has chosen.
fn settings<const N: usize>(all: [(&str, Option<String>); N]) -> BTreeMap<String, String> {
    let chosen = all.into_iter();
    let chosen = chosen.filter_map(|(name, value)| Some((name.to_string(), value?)));
    chosen.collect()
}

/// The active profile, if it is possible to change it.
fn profile_to_change() -> Result<Profile, Failure> {
    let profile = profiles::get_active_profile()?;
    match profile.is_push_supported() {
        true => Ok(profile),
        false => {
            let text = format!("the profile {} can only be read", profile.name());
            let advice = "It is on a web server, or somebody has added it with --read-only.";
            Err(Failure::from(text).with_advice(advice))
        }
    }
}

/// When a change goes to a branch of its own, so that others can look at it first.
#[derive(Clone, Copy)]
enum Branch {
    Always,
    /// If the server doesn't take the change otherwise, and the user wants that
    Offered,
    /// Nobody may be asked.
    Never,
}

impl Branch {
    fn new(propose: bool, may_ask: bool) -> Self {
        match (propose, may_ask) {
            (true, _) => Self::Always,
            (_, true) => Self::Offered,
            _ => Self::Never,
        }
    }
}

/// What has become of a change to a profile
enum Outcome {
    Done,
    /// It waits on a branch of its own.
    Proposed,
    Declined,
}

impl Outcome {
    /// Returns false if the profile is still the same.
    fn is_done(&self) -> Result<bool, Failure> {
        match self {
            Self::Done => Ok(true),
            Self::Proposed => Ok(false),
            Self::Declined => Err(Failure::declined("Nothing was changed.")),
        }
    }
}

fn change_profile(
    profile: &mut Profile,
    change: &Change,
    on: Branch,
) -> Result<Outcome, ProfileError> {
    if !matches!(on, Branch::Always) {
        let reason = match profile.change(change) {
            Ok(()) => return Ok(Outcome::Done),
            Err(ProfileError::Refused(reason)) => reason,
            Err(error) => return Err(error),
        };
        let question = "Put this change on a branch of its own?";
        let question = format!("{}\n{question}", profile.describe_refusal(&reason));
        let answer = match on {
            Branch::Never => None,
            _ => input::offer(&printable(&question)),
        };
        match answer {
            Some(true) => {}
            Some(false) => return Ok(Outcome::Declined),
            None => return Err(ProfileError::Refused(reason)),
        }
    }
    let Some(proposal) = profile.propose(change)? else {
        return Ok(Outcome::Done);
    };
    let Proposal { branch, into, link } = proposal;
    done!("Sent the change to the branch {branch}");
    note!(
        "The profile {} stays as it is until somebody merges that into {into}.",
        profile.name()
    );
    // Without this, nothing happens at all, so it is there with --quiet as well.
    write_error(&one_line(&match link {
        Some(link) => format!("Open the pull request: {link}"),
        None => format!("Open a pull request for the branch {branch} on your Git server."),
    }));
    Ok(Outcome::Proposed)
}

/// Adds an environment that has just been created.
fn add_to_profile(
    profile: Option<Profile>,
    env: Environment,
    propose: bool,
) -> Result<(), Failure> {
    let Some(mut profile) = profile else {
        return Ok(());
    };
    let name = name_of(&env);
    let branch = Branch::new(propose, true);
    let result = change_profile(&mut profile, &Change::Put(env), branch);
    let profile = profile.name();
    match result {
        Ok(Outcome::Done) => done!("Added {name} to the profile {profile}"),
        Ok(Outcome::Proposed) => {}
        Ok(Outcome::Declined) => {
            return Err(Failure::declined(format!(
                "{name} was not added to the profile {profile}. `slv env add` can do that later."
            )));
        }
        Err(error) => {
            // The same command would only create one more environment.
            let advice = match error {
                ProfileError::Refused(_) => {
                    "It exists now, so add it with `slv env add` and its definition. If your team reviews changes first, --propose puts it on a branch of its own."
                }
                ProfileError::RefusedBranch(..) => {
                    "It exists now, so add it to environments.yaml yourself, on a branch that the server takes."
                }
                _ => "It exists now, so add it with `slv env add` and its definition.",
            };
            let text = format!("the environment was not added to the profile {profile}: {error}");
            return Err(Failure::from(text).with_advice(advice));
        }
    }
    Ok(())
}

/// Whoever joins a team, or has just changed its rules, sees which ones apply.
fn tell_rules(profile: &Profile) -> Result<(), ProfileError> {
    match profile.get_settings()?.access_only_for_team {
        Some(Action::Block) => note!("Only its environments get access to vaults."),
        Some(Action::Warn) => note!("SLV warns if others get access to vaults."),
        None => {}
    }
    Ok(())
}

fn handle_profile(command: ProfileCommands) -> Result<(), Failure> {
    let explain = |error: ProfileError, name: &str| match error {
        ProfileError::ProfileNotFound if !name.is_empty() => {
            let failure = Failure::not_found(format!("there is no profile {name}"));
            failure.with_advice("`slv profile list` shows those that you have.")
        }
        ProfileError::ProfileExistsAlready => format!("there is a profile {name} already").into(),
        error => error.into(),
    };
    match command {
        ProfileCommands::New { sub } => {
            let (name, kind, read_only, sync_interval, settings, allow_http) = match sub {
                ProfileNewSub::Http {
                    name,
                    read_only,
                    sync_interval,
                    url,
                    auth_header,
                    allow_http,
                } => {
                    let settings = settings([("url", Some(url)), ("auth-header", auth_header)]);
                    (name, "http", read_only, sync_interval, settings, allow_http)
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
                    let settings = settings([
                        ("repo", Some(repo)),
                        ("branch", branch),
                        ("committer-email", committer_email),
                        ("committer-name", committer_name),
                        ("username", username),
                        ("token", token),
                        ("ssh-key", ssh_key),
                    ]);
                    (name, "git", read_only, sync_interval, settings, allow_http)
                }
            };
            let interval = profiles::parse_duration(&sync_interval)?;
            profiles::new(&name, kind, read_only, interval, settings, allow_http)
                .map_err(|error| explain(error, &name))?;
            match profiles::get_active_profile_name().is_ok_and(|active| active == name) {
                true => done!("Added the profile {name}, which is active now"),
                false => {
                    done!("Added the profile {name}");
                    note!("Another profile is active. `slv profile activate` changes that.");
                }
            }
            // The profile is there, whatever is wrong with its rules.
            if let Err(error) = tell_rules(&profiles::get(&name)?) {
                notices::add(error.to_string());
            }
        }
        ProfileCommands::Activate { name } => {
            profiles::set_active_profile(&name).map_err(|error| explain(error, &name))?;
            done!("{name} is the active profile now");
        }
        ProfileCommands::List { format } => {
            let names = profiles::list()?;
            if names.is_empty() && format.is_none() {
                note!("There are no profiles yet. Add one with `slv profile new`.");
            }
            show::profiles(names, format)?;
        }
        ProfileCommands::Sync => {
            let mut profile = profiles::get_active_profile()?;
            profile.pull()?;
            done!("Updated the profile {}", profile.name());
            tell_rules(&profile)?;
        }
        ProfileCommands::Delete { name } => {
            profiles::delete(&name).map_err(|error| explain(error, &name))?;
            done!("Removed the profile {name} from this computer");
        }
    }
    Ok(())
}

fn show_vault(file: &str, format: Option<DataFormat>) -> Result<(), Failure> {
    let mut vault = open_vault(file)?;
    if format.is_none()
        && let Err(Failure { text, .. }) = unlock_vault(&mut vault)
    {
        note!("The values stay locked: {text}.");
    }
    show::vault(&vault, file, format)
}

fn handle_vault(vault: Option<String>, command: VaultCommands) -> Result<(), Failure> {
    // Only one of the commands needs no vault.
    let vault_file = match &command {
        VaultCommands::List(_) => String::new(),
        _ => required(vault)?,
    };
    match command {
        VaultCommands::List(args) => return list_vaults(args),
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
            let pq = bool_flag(quantum_safe) && !ecc;
            let named = find_public_keys(&env_pubkey, &env_search, env_self, env_k8s, pq)?;
            let readers = new_readers(&[], named)?;
            let file = match is_vault_file_name(&vault_file) {
                true => vault_file,
                false => format!("{vault_file}.slv.yaml"),
            };
            let name = name.unwrap_or_default();
            let namespace = k8s_namespace.unwrap_or_default();
            Vault::new(&file, &name, &namespace, hash, pq, &readers)
                .map_err(|error| explain(error, &file))?;
            done!("Created {file} for {}", names_of(&readers));
        }
        VaultCommands::Update {
            name,
            k8s_namespace,
            k8s_secret,
            k8s_secret_type,
        } => {
            let mut vault = open_to_change(&vault_file)?;
            let secret = match k8s_secret.as_deref() {
                None => None,
                Some("-") => Some(input::read_buffer_from_stdin(
                    "Enter the Kubernetes secret as YAML or JSON",
                )),
                Some(file) if [".yaml", ".yml", ".json"].iter().any(|e| file.ends_with(e)) => {
                    Some(read_file(file)?)
                }
                Some(_) => {
                    let text = "--k8s-secret needs a .yaml, .yml or .json file, or - for the input";
                    return Err(Failure::wrong_use(text));
                }
            };
            let before = std::fs::read(&vault_file).ok();
            vault.update(
                name.as_deref().unwrap_or(""),
                k8s_namespace.as_deref().unwrap_or(""),
                k8s_secret_type.as_deref().unwrap_or(""),
                secret.as_deref(),
            )?;
            match std::fs::read(&vault_file).ok() == before {
                true => note!("There was nothing to change in {vault_file}."),
                false => done!("Updated {vault_file}"),
            }
        }
        VaultCommands::Put {
            name,
            value,
            secret,
            file,
            plaintext,
            force,
        } => {
            let mut vault = open_to_change(&vault_file)?;
            if secret.is_some() {
                notices::add("--secret is called --value now");
            }
            let value = value.filter(|value| !value.is_empty()).or(secret);
            let value = value.unwrap_or_default();
            if let Some(name) = &name {
                put(&mut vault, &vault_file, name, &value, plaintext, force)?;
            }
            if name.is_none() || file.is_some() {
                import(&mut vault, &vault_file, file.as_deref(), force)?;
            }
        }
        VaultCommands::Get {
            name,
            base64,
            with_metadata,
            format,
            commit,
        } => {
            let format = match format.as_deref() {
                None | Some("") => None,
                Some(text) => Some(Format::from_name(text).ok_or_else(|| {
                    Failure::wrong_use(format!("there is no format {text:?}"))
                        .with_advice("Use json, yaml or envar.")
                })?),
            };
            let mut vault = match commit {
                Some(commit) => history::open_at(&vault_file, &commit, name.as_deref())?,
                None => open_vault(&vault_file)?,
            };
            if with_metadata && !matches!(format, Some(Format::Json | Format::Yaml)) {
                notices::add("--with-metadata only has an effect along with --format json or yaml");
            }
            if format.is_none() && name.is_none() {
                unlock_vault(&mut vault)?;
                return show::vault(&vault, &vault_file, None);
            }
            let mut entries = read_entries(&mut vault, &vault_file, name.as_deref())?;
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
        }
        VaultCommands::History { name, format } => {
            history::show(&vault_file, name.as_deref(), format)?;
        }
        VaultCommands::Restore {
            names,
            commit,
            force,
        } => history::restore(&vault_file, &names, &commit, force)?,
        VaultCommands::Run { .. } => unreachable!("it has an exit code of its own"),
        VaultCommands::Delete { names } => {
            let mut vault = open_to_change(&vault_file)?;
            // Several names can be in one text, unless there is an old item that is called so.
            let split = |name: &String| match vault.item_exists(name) {
                true => vec![name.clone()],
                false => name.split(',').map(str::to_string).collect(),
            };
            let names: Vec<String> = names.iter().flat_map(split).collect();
            let missing = names.iter().filter(|name| !vault.item_exists(name));
            let missing: Vec<_> = missing.collect();
            if !missing.is_empty() {
                let advice = match missing.len() < names.len() {
                    true => "So nothing was removed.",
                    false => "",
                };
                return Err(missing_secrets(&missing, &vault_file).with_advice(advice));
            }
            vault.delete_items(&names)?;
            done!("Removed {} from {vault_file}", list(&names));
        }
        VaultCommands::Ref {
            file,
            name,
            preview,
            force,
        } => {
            check_file(&file)?;
            let mut vault = open_to_change(&vault_file)?;
            let name = name.unwrap_or_default();
            let result = vault.ref_file(&file, &name, force, true, preview);
            let result = result.map_err(|error| {
                let advice = match error {
                    VaultError::ItemNameRequired => "Give it one with -n.",
                    VaultError::ItemExistsAlready => {
                        "Choose another name with -n, or replace the value with --force."
                    }
                    _ => "",
                };
                Failure::from(error).with_advice(advice)
            })?;
            match (preview, result.count, result.format) {
                (true, ..) => print_file(result.content.as_bytes()),
                (_, 0, _) => note!("There is nothing to move in {file}."),
                (_, _, "") => done!("Moved {file} into {vault_file} as {name}"),
                (_, values, _) => {
                    done!(
                        "Moved {} from {file} into {vault_file}",
                        count(values, "value")
                    );
                }
            }
        }
        VaultCommands::Deref { file, preview } => {
            check_file(&file)?;
            let mut vault = open_vault(&vault_file)?;
            unlock_vault(&mut vault)?;
            let result = vault.deref(&file, preview)?;
            match preview {
                true => print_file(&result),
                false => done!("Put the values of {vault_file} into {file}"),
            }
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
            let mut vault = open_to_change(&vault_file)?;
            let pq = bool_flag(quantum_safe) && !ecc;
            let named = find_public_keys(&env_pubkey, &env_search, env_self, env_k8s, pq)?;
            match sub {
                // The root environment gets access along with others, but never loses it along with
                // them.
                VaultAccessSub::Grant => {
                    let named = new_readers(&vault.list_accessors()?, named)?;
                    unlock_vault(&mut vault)?;
                    let mut new = Vec::new();
                    for reader in &named {
                        if vault.share(reader)? {
                            new.push(reader.clone());
                        }
                    }
                    match new.is_empty() {
                        true => note!("{} can already read {vault_file}.", names_of(&named)),
                        false => done!("{} can read {vault_file} now", names_of(&new)),
                    }
                }
                VaultAccessSub::Remove => {
                    let mut readers = vault.list_accessors()?;
                    readers.retain(|reader| named.iter().any(|key| key.has_same_owner(reader)));
                    if readers.is_empty() {
                        note!("{} had no access to {vault_file}.", names_of(&named));
                        return Ok(());
                    }
                    unlock_vault(&mut vault)?;
                    vault.revoke(&named, pq)?;
                    done!("{} can't read {vault_file} any more", names_of(&readers));
                    note!(
                        "Whoever has read a value before may still know it. A new value is safer."
                    );
                }
            }
        }
    }
    Ok(())
}

fn list_vaults(args: VaultListArgs) -> Result<(), Failure> {
    let folder = args.dir.unwrap_or_default();
    if !folder.is_empty() && !Path::new(&folder).is_dir() {
        return Err(Failure::not_found(format!("there is no folder {folder}")));
    }
    let files = helpers::list_vault_files(&folder, args.recursive)?;
    // With the folder in front, other commands can use them as they are.
    let files = files.into_iter().map(|file| {
        let file = Path::new(&folder).join(file);
        file.to_string_lossy().into_owned()
    });
    let files: Vec<String> = files.collect();
    if files.is_empty() && args.format.is_none() {
        let place = match folder.as_str() {
            "" => "this folder",
            folder => folder,
        };
        match args.recursive {
            true => note!("There are no vaults in {place} and below."),
            false => note!("There are no vaults in {place}. With -r, SLV also looks below."),
        }
        return Ok(());
    }
    if args.details || args.format.is_some() {
        return show::vaults(files, args.format);
    }
    for file in files {
        say!("{}", one_line(&file));
    }
    Ok(())
}

fn put(
    vault: &mut Vault,
    vault_file: &str,
    name: &str,
    value: &str,
    plaintext: bool,
    force: bool,
) -> Result<(), Failure> {
    let is_known = vault.item_exists(name);
    if is_known && !force {
        let otherwise = Failure::from(format!("{name} is already in {vault_file}"));
        let otherwise = otherwise.with_advice("Add --force to replace it.");
        // The question would take a value from the input for the answer.
        if value == "-" {
            return Err(otherwise);
        }
        confirm(&format!("Replace {name} in {vault_file}?"), otherwise)?;
    }
    let value = match value {
        "" => {
            let advice = "Pass the value with --value, or --value - to read it from the input.";
            ask_for(&format!("Value of {name}"), advice)?
        }
        "-" => input::read_buffer_from_stdin(&printable(&format!("Enter the value of {name}"))),
        value => value.as_bytes().to_vec(),
    };
    vault.put(name, &value, !plaintext)?;
    match is_known {
        true => done!("Replaced {name} in {vault_file}"),
        false => done!("Added {name} to {vault_file}"),
    }
    Ok(())
}

fn import(
    vault: &mut Vault,
    vault_file: &str,
    file: Option<&str>,
    force: bool,
) -> Result<(), Failure> {
    let (data, source) = match file {
        Some(file) => (read_file(file)?, format!(" from {file}")),
        None => {
            let advice = "Name a file with --file, or a secret with -n.";
            let data = ask_for("YAML, JSON or NAME=value lines to import", advice)?;
            (data, String::new())
        }
    };
    let mut existing = vault.names_in_import(&data)?;
    existing.retain(|name| vault.item_exists(name));
    if !existing.is_empty() && !force {
        let verb = if existing.len() == 1 { "is" } else { "are" };
        let otherwise = Failure::from(format!(
            "{} {verb} already in {vault_file}",
            list(&existing)
        ));
        let otherwise = otherwise.with_advice("Add --force to replace what is there.");
        // A script has never been asked here, so it may not expect that SLV reads its input.
        if !input::is_interactive() {
            return Err(otherwise);
        }
        confirm(
            &format!("Replace {} in {vault_file}?", all(&existing)),
            otherwise,
        )?;
    }
    match vault.import(&data, true, true)? {
        0 => note!("There is nothing to import{source}."),
        values => done!(
            "Imported {}{source} into {vault_file}",
            count(values, "secret")
        ),
    }
    Ok(())
}

/// What went wrong before the program has even started, as other programs say it that start one.
const RUN_FAILED: i32 = 125;
const CAN_NOT_START: i32 = 126;
const NO_SUCH_PROGRAM: i32 = 127;

/// Runs a program with the secrets. SLV itself says nothing then, so the output is that of the program
/// alone.
fn run_program(
    vault: Option<String>,
    prefix: Option<String>,
    command: Option<String>,
    args: Vec<String>,
) -> Result<i32, Failure> {
    let failed = |failure: Failure| Failure {
        code: RUN_FAILED,
        ..failure
    };
    let vault_file = required(vault).map_err(failed)?;
    let variables = || {
        let mut vault = open_vault(&vault_file)?;
        unlock_vault(&mut vault)?;
        let prefix = prefix.unwrap_or_default();
        Ok(export::command_environment(&vault, &prefix)?)
    };
    let variables = variables().map_err(failed)?;
    let command = command.filter(|command| !command.trim().is_empty());
    let is_shell = args.is_empty() && command.is_none();
    let words = match (args.is_empty(), command) {
        (false, _) => args,
        (true, Some(command)) => command.split_whitespace().map(str::to_string).collect(),
        (true, None) => {
            let shell = std::env::var("SHELL").unwrap_or_default();
            match shell.split_whitespace().map(str::to_string).collect() {
                // It can have arguments, but it can also be in a folder such as `Program Files`.
                _ if commons::file_exists(&shell) => vec![shell],
                words if words != Vec::<String>::new() => words,
                _ if cfg!(windows) => vec!["cmd".to_string()],
                _ => {
                    let failure = Failure::from("SLV doesn't know your shell".to_string());
                    let advice = "Set SHELL, or name a program: slv vault run -v FILE -- PROGRAM";
                    return Err(failed(failure.with_advice(advice)));
                }
            }
        }
    };
    let (program, args) = words.split_first().expect("at least one word");
    let mut command = std::process::Command::new(commons::program(program));
    command.args(args).env_clear().envs(variables);
    if is_shell {
        note!(
            "This shell has the secrets of {vault_file} as environment variables. `exit` ends it."
        );
    }
    show_notices();
    replace_with(command).map_err(|error| match error.kind() {
        ErrorKind::NotFound => {
            Failure::new(NO_SUCH_PROGRAM, format!("there is no program {program}"))
        }
        _ => Failure::new(
            CAN_NOT_START,
            format!("{program} can't be started: {error}"),
        ),
    })
}

/// Puts a program in the place of SLV, so this only returns if that fails. Whoever stops a container
/// or presses Ctrl+C means the program, which may have something to finish. This way, it gets every
/// signal itself, and its end is what everybody else sees.
#[cfg(unix)]
fn replace_with(mut command: std::process::Command) -> std::io::Result<i32> {
    Err(std::os::unix::process::CommandExt::exec(&mut command))
}

/// Windows has no way to do that. SLV waits for the program, and returns its exit code. Ctrl+C is for both
/// there, but only the program knows what to do then.
#[cfg(not(unix))]
fn replace_with(mut command: std::process::Command) -> std::io::Result<i32> {
    let _ = ctrlc::set_handler(|| {});
    Ok(command.status()?.code().unwrap_or(1))
}

/// Reads one item, which is an error if it doesn't exist, or all of them.
fn read_entries(
    vault: &mut Vault,
    vault_file: &str,
    name: Option<&str>,
) -> Result<Vec<Entry>, Failure> {
    let items = match name {
        None => {
            unlock_vault(vault)?;
            vault.get_all_items()?
        }
        Some(name) => {
            let item = vault.get(name).map_err(|error| match error {
                VaultError::ItemNotFound => missing_secrets(&[name], vault_file),
                error => error.into(),
            })?;
            if !item.is_plaintext() {
                unlock_vault(vault)?;
            }
            BTreeMap::from([(name.to_string(), item)])
        }
    };
    let entries = items.iter().map(|(name, item)| {
        let entry = Entry::new(name, item);
        entry.map_err(|error| format!("the value of {name} can't be read: {error}").into())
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
        // This is also how the help arrives, which has the exit code 0.
        Err(error) => {
            let error = without_aliases(error);
            let _ = error.print();
            return error.exit_code();
        }
    };
    if cli.quiet {
        output::be_quiet();
    }
    let result = run_command(cli);
    show_notices();
    result.unwrap_or_else(|failure| {
        print_failure(&failure);
        failure.code
    })
}

#[cfg(test)]
mod documentation;
