//! Application constants and compile-time build metadata.

use std::sync::OnceLock;

/// Lowercase application name used for paths, annotations, and keyring service.
pub const APP_NAME_LOWERCASE: &str = "slv";
/// Uppercase application name used in key/string prefixes and messages.
pub const APP_NAME_UPPERCASE: &str = "SLV";

/// Kubernetes CRD group.
pub const K8S_LV_GROUP: &str = "slv.sh";
/// Kubernetes CRD version.
pub const K8S_LV_VERSION: &str = "v1";
/// Kubernetes CRD kind.
pub const K8S_LV_KIND: &str = APP_NAME_UPPERCASE;
/// Annotation carrying the SLV version.
pub const K8S_LV_ANNOTATION_VERSION_KEY: &str = "slv.sh/version";
/// Vault field inside the CRD.
pub const K8S_LV_VAULT_FIELD: &str = "spec";

/// Version without the leading `v`, injected at build time (or `777.77.77`
/// for an unstamped local build).
pub const VERSION_NO_PREFIX: &str = env!("SLV_VERSION");
/// Version with the leading `v`.
pub const VERSION: &str = concat!("v", env!("SLV_VERSION"));
/// RFC3339 commit timestamp injected at build time.
pub const COMMIT_DATE: &str = env!("SLV_COMMIT_DATE");
/// Full git commit hash injected at build time.
pub const FULL_COMMIT: &str = env!("SLV_FULL_COMMIT");
/// Release URL injected at build time.
pub const RELEASE_URL: &str = env!("SLV_RELEASE_URL");
/// Website URL printed in version output.
pub const WEBSITE: &str = "https://slv.sh";
/// Environment variable overriding the app data directory.
pub const ENVAR_SLV_APP_DATA_DIR: &str = "SLV_APP_DATA_DIR";

/// Go `runtime.GOOS` equivalent string.
pub fn go_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    }
}

/// Go `runtime.GOARCH` equivalent string.
pub fn go_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        "arm" => "arm",
        other => other,
    }
}

/// `SLV-<version> (<goos>/<goarch>)` User-Agent used by Go for HTTP requests.
pub fn user_agent() -> String {
    format!(
        "{}-{} ({}/{})",
        APP_NAME_UPPERCASE,
        VERSION,
        go_os(),
        go_arch()
    )
}

/// Go `os.UserConfigDir` equivalent.
pub fn user_config_dir() -> Result<String, String> {
    if cfg!(target_os = "windows") {
        if let Ok(appdata) = std::env::var("AppData")
            && !appdata.is_empty()
        {
            return Ok(appdata);
        }
        return Err("neither $XDG_CONFIG_HOME nor $HOME are defined".to_string());
    }
    if cfg!(target_os = "macos") {
        let home = std::env::var("HOME")
            .map_err(|_| "neither $XDG_CONFIG_HOME nor $HOME are defined".to_string())?;
        return Ok(format!("{home}/Library/Application Support"));
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Ok(xdg);
    }
    let home = std::env::var("HOME")
        .map_err(|_| "neither $XDG_CONFIG_HOME nor $HOME are defined".to_string())?;
    Ok(format!("{home}/.config"))
}

static APP_DATA_DIR: OnceLock<String> = OnceLock::new();

/// Go `config.GetAppDataDir`: `SLV_APP_DATA_DIR` override or user config dir / slv.
/// Like Go, resolve and create the directory once per process.
pub fn get_app_data_dir() -> String {
    APP_DATA_DIR
        .get_or_init(|| {
            if let Ok(root) = std::env::var(ENVAR_SLV_APP_DATA_DIR)
                && !root.is_empty()
            {
                if let Err(err) = std::fs::create_dir_all(&root) {
                    eprintln!("Error in creating the app data directory: {err}");
                    std::process::exit(1);
                }
                return root;
            }
            let root = match user_config_dir() {
                Ok(root) => format!("{root}/{APP_NAME_LOWERCASE}"),
                Err(err) => {
                    eprintln!("Error while getting slv app data path: {err}");
                    std::process::exit(1);
                }
            };
            if let Err(err) = std::fs::create_dir_all(&root) {
                eprintln!("Error in creating the app data directory: {err}");
                std::process::exit(1);
            }
            root
        })
        .clone()
}

/// Go `config.ResetAppDataDir`.
pub fn reset_app_data_dir() -> Result<(), String> {
    let dir = get_app_data_dir();
    std::fs::remove_dir_all(dir).map_err(|e| e.to_string())
}

/// Compiler version recorded for the Rust version-info line.
pub const RUST_VERSION: &str = env!("SLV_RUST_VERSION");
