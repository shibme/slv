//! Modal form submissions and vault new/edit page actions.

use crate::app::{
    App, CONCEALED, ConfirmModal, FormField, FormKind, FormModal, Overlay, expand_path,
    format_env_details,
};
use base64::Engine;
use slv_core::config;
use slv_core::crypto::{PublicKey, SecretKey};
use slv_core::environments::Environment;
use slv_core::envproviders;
use slv_core::export::{self, Entry, Format};
use slv_core::profiles::{self, ProfileError};
use slv_core::session;
use slv_core::vaults::VaultError;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn value(fields: &[FormField], idx: usize) -> String {
    fields
        .get(idx)
        .map(|f| f.value.trim().to_string())
        .unwrap_or_default()
}

fn raw_value(fields: &[FormField], idx: usize) -> String {
    fields.get(idx).map(|f| f.value.clone()).unwrap_or_default()
}

fn checked(fields: &[FormField], idx: usize) -> bool {
    fields.get(idx).map(|f| f.as_bool()).unwrap_or(false)
}

/// The folder is chosen elsewhere, so this has to be the name of a file and nothing more.
fn check_vault_file_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("File name is required");
    }
    if name.contains(['/', '\\']) || name.contains(char::is_control) {
        return Err("File name must not contain / or \\");
    }
    if !name.ends_with(".slv.yaml") && !name.ends_with(".slv.yml") {
        return Err("File name must end with .slv.yaml or .slv.yml");
    }
    Ok(())
}

impl App {
    /// Gives an environment access to the open vault, and the root environment of the profile along
    /// with it. Returns whether that was new.
    fn grant_access(&mut self, public_key: &PublicKey) -> Result<bool, String> {
        let mut keys = vec![public_key.clone()];
        if !self.isolated {
            let root = profiles::get_active_root()
                .map_err(|error| format!("the root environment can't be read: {error}"))?;
            if let Some(root) = root {
                keys.push(PublicKey::from_string(&root.public_key).map_err(|e| e.to_string())?);
            }
        }
        let Some((path, vault, _)) = self.vault.as_mut() else {
            return Err("no vault is open".to_string());
        };
        if !self.isolated {
            let readers = vault.list_accessors().map_err(|e| e.to_string())?;
            profiles::check_new_readers(&readers, &keys[..1]).map_err(|e| e.to_string())?;
        }
        let path = path.clone();
        let mut added = Vec::new();
        for key in &keys {
            added.push(vault.share(key).map_err(|error| error.to_string())?);
        }
        self.refresh_current_vault(&path);
        Ok(added[0])
    }

    pub fn submit_form(&mut self) {
        let Some(Overlay::Form(form)) = self.overlay.take() else {
            return;
        };
        if self.makes_readable(&form) {
            self.ask_before_plaintext(form);
        } else {
            self.handle_form_submit(form.kind, form.title, form.fields);
        }
    }

    /// Whether everybody could read a value after this, although nobody could before.
    fn makes_readable(&self, form: &FormModal) -> bool {
        let (name, is_encrypted) = (value(&form.fields, 0), checked(&form.fields, 2));
        let is_complete = match form.kind {
            FormKind::AddSecret => !name.is_empty() && !raw_value(&form.fields, 1).is_empty(),
            // Without a new value, the current one stays.
            FormKind::EditSecret => true,
            _ => false,
        };
        let is_readable = self.vault.as_ref().is_some_and(|(_, _, items)| {
            let mut items = items.iter();
            items.any(|(other, item)| *other == name && item.is_plaintext())
        });
        is_complete && !is_encrypted && !is_readable
    }

    /// Nobody should give away a secret by accident, such as with a pasted text that ends up in the
    /// wrong field. Without a yes, it's back to the form, with everything that was typed.
    fn ask_before_plaintext(&mut self, form: FormModal) {
        let mut again = form.clone();
        again.focus = 2;
        self.overlay = Some(Overlay::Confirm(ConfirmModal {
            title: "Save without encryption?".to_string(),
            message: format!(
                "Everyone who gets this file could read the value of '{}'.",
                value(&form.fields, 0)
            ),
            buttons: vec!["Back".to_string(), "Save as plain text".to_string()],
            selected: 0,
            danger: true,
            on_confirm: Box::new(move |app| {
                app.handle_form_submit(form.kind, form.title, form.fields);
            }),
            on_cancel: Some(Box::new(move |app| app.show_form(again))),
        }));
    }

    fn handle_form_submit(&mut self, kind: FormKind, title: String, fields: Vec<FormField>) {
        match kind {
            FormKind::AddSecret => {
                let name = value(&fields, 0);
                let secret_value = raw_value(&fields, 1);
                let encrypted = checked(&fields, 2);
                if name.is_empty() || secret_value.is_empty() {
                    self.show_error("Name and value are required");
                    return;
                }
                if self
                    .vault
                    .as_ref()
                    .is_some_and(|(_, vault, _)| vault.item_exists(&name))
                {
                    self.show_confirm(
                        "Confirm Destructive Action",
                        format!("Secret '{name}' already exists. Overwrite it?"),
                        "Overwrite",
                        "Cancel",
                        true,
                        move |app| app.put_secret(&name, secret_value, encrypted, false),
                    );
                } else {
                    self.put_secret(&name, secret_value, encrypted, false);
                }
            }
            FormKind::EditSecret => {
                let name = value(&fields, 0);
                let mut secret_value = raw_value(&fields, 1);
                let encrypted = checked(&fields, 2);
                if secret_value.is_empty() {
                    // The dialog doesn't bring up a secret by itself, so it stays as it is.
                    let item = self
                        .visible_vault_items()
                        .into_iter()
                        .find(|item| item.name == name && !item.plaintext && !item.error);
                    match item {
                        Some(_) if encrypted => {
                            self.set_message(format!("Kept the current value of '{name}'"));
                            return;
                        }
                        Some(item) => secret_value = item.value,
                        None => {
                            self.show_error("Name and value are required");
                            return;
                        }
                    }
                }
                self.put_secret(&name, secret_value, encrypted, true);
            }
            FormKind::ImportSecrets => {
                let file = expand_path(&value(&fields, 0));
                let force = checked(&fields, 1);
                if file.is_empty() {
                    self.show_error("File path is required");
                    return;
                }
                let data = match fs::read(&file) {
                    Ok(data) => data,
                    Err(error) => {
                        self.show_error(format!("Error reading file: {error}"));
                        return;
                    }
                };
                let Some((path, vault, _)) = self.vault.as_mut() else {
                    return;
                };
                let path = path.clone();
                match vault.import(&data, force, true) {
                    Ok(count) => {
                        self.set_message(match count {
                            0 => format!("There is nothing to import in {file}"),
                            _ => format!("Imported {count} item(s) from {file}"),
                        });
                        self.refresh_current_vault(&path);
                    }
                    Err(error) => self.show_error(format!("Error importing secrets: {error}")),
                }
            }
            FormKind::Unlock => {
                let input = value(&fields, 0);
                let key = if input.starts_with("SLV_ESK_") {
                    SecretKey::from_string(&input).map_err(|e| e.to_string())
                } else {
                    envproviders::get_secret_key_from_secret_binding(&input)
                        .map_err(|e| e.to_string())
                };
                match key {
                    Ok(secret_key) => {
                        let Some((path, vault, _)) = self.vault.as_mut() else {
                            return;
                        };
                        let path = path.clone();
                        match vault.unlock(&secret_key) {
                            Ok(()) => {
                                self.set_message("Vault unlocked");
                                self.refresh_current_vault(&path);
                            }
                            Err(error) => {
                                self.show_error(format!("Error unlocking vault: {error}"))
                            }
                        }
                    }
                    Err(error) => self.show_error(format!("Invalid key/binding: {error}")),
                }
            }
            FormKind::EditVaultMetadata => {
                let name = value(&fields, 0);
                let namespace = value(&fields, 1);
                let secret_type = value(&fields, 2);
                let Some((path, vault, _)) = self.vault.as_mut() else {
                    return;
                };
                let path = path.clone();
                match vault.update(&name, &namespace, &secret_type, None) {
                    Ok(()) => {
                        self.set_message("Updated vault metadata");
                        self.refresh_current_vault(&path);
                    }
                    Err(error) => {
                        self.show_error(format!("Error updating vault metadata: {error}"))
                    }
                }
            }
            FormKind::GrantAccess => {
                let pk_str = value(&fields, 0);
                match PublicKey::from_string(&pk_str) {
                    Ok(public_key) => match self.grant_access(&public_key) {
                        Ok(true) => self.set_message("Access granted"),
                        Ok(false) => self.set_message("Access already exists"),
                        Err(error) => self.show_error(format!("Error granting access: {error}")),
                    },
                    Err(error) => self.show_error(format!("Invalid public key: {error}")),
                }
            }
            FormKind::RevokeAccess => {
                let pk_str = value(&fields, 0);
                match PublicKey::from_string(&pk_str) {
                    Ok(public_key) => {
                        let Some((path, vault, _)) = self.vault.as_mut() else {
                            return;
                        };
                        let path = path.clone();
                        match vault.revoke(&[public_key], true) {
                            Ok(0) => self.show_info("This environment has no access to the vault."),
                            Ok(_) => {
                                self.set_message("Access revoked");
                                self.refresh_current_vault(&path);
                            }
                            Err(error) => {
                                self.show_error(format!("Error revoking access: {error}"))
                            }
                        }
                    }
                    Err(error) => self.show_error(format!("Invalid public key: {error}")),
                }
            }
            FormKind::EditEnvironment => {
                let name = value(&fields, 0);
                let email = value(&fields, 1);
                let tags_raw = value(&fields, 2);
                let Some(mut env) = self.selected_environment() else {
                    self.show_error("No environment selected");
                    return;
                };
                env.name = name;
                env.email = email;
                env.tags = tags_raw
                    .split(',')
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect();
                let label = if env.name.is_empty() {
                    "Unnamed".to_string()
                } else {
                    env.name.clone()
                };
                match profiles::get_active_profile() {
                    Ok(mut profile) => match profile.put_env(env) {
                        Ok(()) => {
                            self.set_message(format!("Updated environment: {label}"));
                            self.refresh_environments_page();
                        }
                        Err(error) => {
                            self.show_error(format!("Error updating environment: {error}"))
                        }
                    },
                    Err(error) => self.show_error(format!("No active profile: {error}")),
                }
            }
            FormKind::FilterVaults => {
                self.vault_filter = value(&fields, 0);
                self.vault_file_selected = 0;
                self.update_vault_files_for_displayed_dir();
                self.set_message("Filter updated");
            }
            FormKind::FilterProfiles => {
                self.profile_filter = value(&fields, 0);
                self.profile_selected = 0;
                self.reload_profiles();
                self.set_message("Profile filter updated");
            }
            FormKind::FilterVaultItems => {
                self.vault_item_filter = value(&fields, 0);
                self.vault_item_selected = 1;
                self.set_message("Item filter updated");
            }
            FormKind::ExportVault | FormKind::ExportItem => {
                let format = value(&fields, 0).to_lowercase();
                let format = if format.is_empty() {
                    "json".to_string()
                } else {
                    format
                };
                let encode_b64 = checked(&fields, 1);
                let with_metadata = checked(&fields, 2);
                let only_item = if kind == FormKind::ExportItem {
                    let items = self.visible_vault_items();
                    let idx = self.vault_item_selected.saturating_sub(1);
                    items.get(idx).map(|item| item.name.clone())
                } else {
                    None
                };
                let export = |conceal| {
                    self.build_export(
                        &format,
                        encode_b64,
                        with_metadata,
                        only_item.as_deref(),
                        conceal,
                    )
                };
                match export(false).and_then(|text| Ok((text, export(true)?))) {
                    Ok((result, concealed)) => {
                        let title = if let Some(item) = only_item {
                            format!("Export {item} ({format})")
                        } else {
                            format!("Export ({format})")
                        };
                        self.show_secret_text(&title, result, concealed);
                    }
                    Err(error) => {
                        self.show_error(error.to_string());
                    }
                }
                let _ = title;
            }
            FormKind::DerefFile => {
                let file = expand_path(&value(&fields, 0));
                let preview = checked(&fields, 1);
                if file.is_empty() {
                    self.show_error("File path is required");
                    return;
                }
                let Some((_, vault, _)) = &self.vault else {
                    return;
                };
                if vault.is_locked() {
                    self.show_error(
                        "Cannot dereference while the vault is locked. Press l to unlock it first.",
                    );
                    return;
                }
                match vault.deref(&file, preview) {
                    Ok(result) => {
                        if preview {
                            // The references stand in for the secrets.
                            let concealed = fs::read_to_string(&file).unwrap_or_default();
                            let result = String::from_utf8_lossy(&result).into_owned();
                            self.show_secret_text("Dereference Preview", result, concealed);
                        } else {
                            self.set_message(format!("Dereferenced {file}"));
                        }
                    }
                    Err(error) => self.show_error(format!("Error dereferencing file: {error}")),
                }
            }
            FormKind::RefFile => {
                let file = expand_path(&value(&fields, 0));
                let prefix = value(&fields, 1);
                let force = checked(&fields, 2);
                let preview = checked(&fields, 3);
                if file.is_empty() {
                    self.show_error("File path is required");
                    return;
                }
                let Some((path, vault, _)) = self.vault.as_mut() else {
                    return;
                };
                let path = path.clone();
                match vault.ref_file(&file, &prefix, force, true, preview) {
                    Ok(result) if preview => {
                        self.show_text("Reference Preview", result.content, true);
                    }
                    Ok(result) => {
                        self.set_message(match result.count {
                            0 => format!("There is no text to move in {file}"),
                            count => format!("Moved {count} value(s) from {file} into the vault"),
                        });
                        self.refresh_current_vault(&path);
                    }
                    Err(VaultError::ItemNameRequired) => {
                        self.show_error("Secret prefix is required for non-YAML/JSON files");
                    }
                    Err(VaultError::ItemExistsAlready) => {
                        self.show_error(
                            "Conflict found. Use a different prefix or enable overwrite.",
                        );
                    }
                    Err(error) => self.show_error(format!("Error referencing file: {error}")),
                }
            }
            FormKind::GrantK8sAccess => {
                let pq = checked(&fields, 0);
                if self
                    .vault
                    .as_ref()
                    .is_some_and(|(_, vault, _)| vault.is_locked())
                {
                    self.show_error("Cannot grant access while the vault is locked. Press l to unlock it first.");
                    return;
                }
                if self.isolated {
                    self.show_error("Error getting Kubernetes public key: Kubernetes environment lookup is unavailable in isolated mode");
                    return;
                }
                match session::get_cluster_public_key(pq) {
                    Ok(public_key_str) => match PublicKey::from_string(&public_key_str) {
                        Ok(public_key) => match self.grant_access(&public_key) {
                            Ok(_) => {
                                self.set_message("Granted vault access to Kubernetes environment")
                            }
                            Err(error) => {
                                self.show_error(format!("Error granting vault access: {error}"))
                            }
                        },
                        Err(error) => {
                            self.show_error(format!("Invalid Kubernetes public key: {error}"))
                        }
                    },
                    Err(error) => {
                        self.show_error(format!("Error getting Kubernetes public key: {error}"))
                    }
                }
            }
            FormKind::RunVault => {
                let command_line = value(&fields, 0);
                let prefix = value(&fields, 1);
                if self.isolated {
                    self.set_message("Command execution skipped in isolated mode");
                    return;
                }
                let Some((_, vault, _)) = &self.vault else {
                    return;
                };
                if vault.is_locked() {
                    self.show_error(
                        "Cannot run with secrets while the vault is locked. Press l to unlock it first.",
                    );
                    return;
                }
                let envs = match export::command_environment(vault, &prefix) {
                    Ok(envs) => envs,
                    Err(error) => {
                        self.show_error(format!("Error loading secrets: {error}"));
                        return;
                    }
                };
                let argv: Vec<String> = if command_line.is_empty() {
                    let shell = std::env::var("SHELL")
                        .ok()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| {
                            if cfg!(target_os = "windows") {
                                "cmd.exe".to_string()
                            } else {
                                "/bin/sh".to_string()
                            }
                        });
                    vec![shell]
                } else {
                    command_line
                        .split_whitespace()
                        .map(str::to_string)
                        .collect()
                };
                if argv.is_empty() {
                    self.show_error("Command is empty");
                    return;
                }
                self.pending_command = Some(crate::app::PendingCommand {
                    program: argv[0].clone(),
                    args: argv[1..].to_vec(),
                    envs,
                });
            }
            FormKind::TransformK8s => {
                let file = expand_path(&value(&fields, 0));
                if file.is_empty() {
                    self.show_error("Secret file path is required");
                    return;
                }
                let data = match fs::read(&file) {
                    Ok(data) => data,
                    Err(error) => {
                        self.show_error(format!("Error reading file: {error}"));
                        return;
                    }
                };
                let Some((path, vault, _)) = self.vault.as_mut() else {
                    return;
                };
                let path = path.clone();
                match vault.update("", "", "", Some(&data)) {
                    Ok(()) => {
                        self.set_message("Transformed K8s Secret into vault");
                        self.refresh_current_vault(&path);
                    }
                    Err(error) => {
                        self.show_error(format!("Error transforming K8s Secret: {error}"))
                    }
                }
            }
            FormKind::NewProfileHttp | FormKind::NewProfileGit => {
                let remote_type = if kind == FormKind::NewProfileGit {
                    "git"
                } else {
                    "http"
                };
                let name = value(&fields, 0);
                if name.is_empty() {
                    self.show_error("Profile name is required");
                    return;
                }
                let read_only = checked(&fields, 1);
                let interval_raw = value(&fields, 2);
                let interval = if interval_raw.is_empty() {
                    profiles::DEFAULT_SYNC_INTERVAL
                } else {
                    match profiles::parse_duration(&interval_raw) {
                        Ok(duration) => duration,
                        Err(error) => {
                            self.show_error(format!("Invalid sync interval: {error}"));
                            return;
                        }
                    }
                };
                let args = profiles::get_remote_type_args(remote_type);
                let mut config = BTreeMap::new();
                for (idx, arg) in args.iter().enumerate() {
                    let val = value(&fields, idx + 3);
                    if arg.required && val.is_empty() {
                        self.show_error(format!("{} is required", arg.name));
                        return;
                    }
                    if !val.is_empty() {
                        config.insert(arg.name.to_string(), val);
                    }
                }
                self.create_profile(name, remote_type, read_only, interval, config, false);
            }
            FormKind::RenameVault => {
                let new_name = value(&fields, 0);
                if let Err(error) = check_vault_file_name(&new_name) {
                    self.show_error(error);
                    return;
                }
                let Some(file) = self.selected_vault_file() else {
                    self.show_error("No vault files available to rename");
                    return;
                };
                let new_path = file
                    .path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(&new_name);
                if new_path.exists() {
                    self.show_error(format!("File '{new_name}' already exists"));
                    return;
                }
                match fs::rename(&file.path, &new_path) {
                    Ok(()) => {
                        self.refresh_vault_browser();
                        self.show_info(format!("Vault renamed to '{new_name}'"));
                    }
                    Err(error) => self.show_error(format!("Error renaming vault: {error}")),
                }
            }
            FormKind::ResetConfirm => {
                if raw_value(&fields, 0).trim().eq_ignore_ascii_case("yes") {
                    match config::reset_app_data_dir() {
                        Ok(()) => {
                            self.reload_profiles();
                            self.reload_environments();
                            self.set_message("System reset successful");
                            self.show_info(
                                "System reset successful. Restart the TUI to clear any in-memory session state.",
                            );
                        }
                        Err(error) => {
                            self.show_error(format!("Error resetting local installation: {error}"))
                        }
                    }
                } else {
                    self.show_error("Reset cancelled: type YES to confirm");
                }
            }
            FormKind::SelfBinding => {
                let binding = value(&fields, 0);
                if binding.is_empty() {
                    self.show_error("Secret binding is required");
                    return;
                }
                if let Some(mut env) = self.pending_self_env.take() {
                    env.binding = binding;
                    self.finish_register_self(env);
                } else {
                    self.show_error("Environment not available");
                }
            }
            FormKind::RecursiveSearch => {
                let dir = value(&fields, 0);
                let dir = if dir.is_empty() {
                    self.displayed_directory().display().to_string()
                } else {
                    expand_path(&dir)
                };
                let query = value(&fields, 1).to_lowercase();
                match slv_core::helpers::list_vault_files(&dir, true) {
                    Ok(mut files) => {
                        files.sort();
                        let mut items = Vec::new();
                        for rel in files {
                            if !query.is_empty() && !rel.to_lowercase().contains(&query) {
                                continue;
                            }
                            let full = if Path::new(&rel).is_absolute() {
                                PathBuf::from(&rel)
                            } else {
                                Path::new(&dir).join(&rel)
                            };
                            let label = rel.clone();
                            let description = full.display().to_string();
                            items.push(crate::app::ActionItem {
                                label,
                                description,
                                danger: false,
                                action: Box::new(move |app| app.open_vault(full.clone())),
                            });
                        }
                        if items.is_empty() {
                            self.show_info("No vault files found matching the search.");
                        } else {
                            self.show_action_menu(
                                &format!("Recursive Vault Search ({})", items.len()),
                                items,
                            );
                        }
                    }
                    Err(error) => self.show_error(format!("Error listing vaults: {error}")),
                }
            }
            FormKind::EnvK8sView => {
                let prefer_pq = checked(&fields, 0);
                let cluster = session::get_k8s_cluster_info();
                let key = session::get_cluster_public_key(prefer_pq);
                match (cluster, key) {
                    (Ok((cname, address, user)), Ok(pk)) => {
                        let profile_env = profiles::get_active_profile()
                            .ok()
                            .and_then(|p| p.get_env(&pk).ok().flatten());
                        let describe = |revealed| {
                            let env = match &profile_env {
                                Some(env) => format_env_details(env, revealed),
                                None => format!("Public Key: {pk}"),
                            };
                            format!(
                                "{env}\n\nK8s Cluster Info:\nName: {cname}\nAddress: {address}\nUser: {user}"
                            )
                        };
                        self.show_secret_text(
                            "Kubernetes Environment",
                            describe(true),
                            describe(false),
                        );
                    }
                    (Err(error), _) => {
                        self.show_error(format!("Error getting Kubernetes cluster info: {error}"))
                    }
                    (_, Err(error)) => self
                        .show_error(format!("Error getting Kubernetes environment key: {error}")),
                }
            }
        }
    }

    fn create_profile(
        &mut self,
        name: String,
        remote_type: &'static str,
        read_only: bool,
        interval: Duration,
        config: BTreeMap<String, String>,
        allow_exposed_credentials: bool,
    ) {
        let result = profiles::new(
            &name,
            remote_type,
            read_only,
            interval,
            config.clone(),
            allow_exposed_credentials,
        );
        match result {
            Ok(()) => {
                self.set_message(format!("Created profile: {name}"));
                self.reload_profiles();
            }
            Err(ProfileError::ExposedCredentials) => self.show_confirm(
                "No Encryption",
                "The address starts with http://, so others on the way could read the credentials. Send them anyway?".to_string(),
                "Send anyway",
                "Cancel",
                true,
                move |app| app.create_profile(name, remote_type, read_only, interval, config, true),
            ),
            Err(error) => self.show_error(format!("Error creating profile: {error}")),
        }
    }

    fn put_secret(&mut self, name: &str, value: String, encrypted: bool, editing: bool) {
        let Some((path, vault, _)) = self.vault.as_mut() else {
            return;
        };
        let path = path.clone();
        match vault.put(name, value.as_bytes(), encrypted) {
            Ok(()) => {
                if !editing {
                    self.set_message(format!("Added item '{name}' to vault"));
                }
                self.refresh_current_vault(&path);
            }
            Err(error) => {
                if editing {
                    self.show_error(format!("Error updating item: {error}"));
                } else {
                    self.show_error(error.to_string());
                }
            }
        }
    }

    fn build_export(
        &self,
        format: &str,
        encode_b64: bool,
        with_metadata: bool,
        only_item: Option<&str>,
        conceal: bool,
    ) -> Result<String, String> {
        let Some((_, vault, _)) = &self.vault else {
            return Err("vault not loaded".to_string());
        };
        let Some(format) = Format::from_name(format) else {
            return Err(format!(
                "unsupported export format {format:?} (use json, yaml or env)"
            ));
        };
        let mut entries = Vec::new();
        for (name, item) in vault.get_all_items().map_err(|e| e.to_string())? {
            if only_item.is_some_and(|only| only != name) {
                continue;
            }
            if !item.is_plaintext() && vault.is_locked() {
                return Err(
                    "cannot export encrypted secrets while the vault is locked. Press l to unlock it first."
                        .to_string(),
                );
            }
            let mut entry = Entry::new(&name, &item)
                .map_err(|e| format!("error getting value for {name}: {e}"))?;
            if conceal && !item.is_plaintext() {
                entry.value = CONCEALED.into();
            } else if encode_b64 {
                let base64 = base64::engine::general_purpose::STANDARD;
                entry.value = base64.encode(&entry.value).into_bytes();
            }
            entries.push(entry);
        }
        let text = export::export(format, &entries, with_metadata)?;
        Ok(String::from_utf8_lossy(&text).into_owned())
    }

    pub fn submit_vault_form(&mut self) {
        let Some(form) = self.vault_form.clone() else {
            return;
        };
        let vault_name = form.name.trim().to_string();
        let file_name = form.file_name.trim().to_string();
        let namespace = form.namespace.trim().to_string();
        if vault_name.is_empty() {
            self.show_error("vault name is required");
            return;
        }
        if let Err(error) = check_vault_file_name(&file_name) {
            self.show_error(error);
            return;
        }
        if !form.editing {
            let vault_path = form.dir.join(&file_name);
            if vault_path.exists() {
                self.show_error(format!("file already exists: {file_name}"));
                return;
            }
        }
        if form.granted.is_empty() {
            if !form.editing {
                let self_env = if self.isolated {
                    None
                } else {
                    Environment::get_self()
                };
                if let Some(self_env) = self_env {
                    self.show_confirm(
                        "Confirm",
                        "No environments granted access. Create the vault sharing access with the self environment?",
                        "Create with Self Environment",
                        "Cancel",
                        false,
                        move |app| {
                            app.add_granted_env(self_env.clone());
                            // Something may be wrong with the root environment.
                            if app.overlay.is_none() {
                                app.submit_vault_form();
                            }
                        },
                    );
                    return;
                }
                self.show_error("No environments granted access. Search and add an environment or public key first.");
                return;
            }
            self.show_error(
                "no environments granted access. please grant access to at least one environment",
            );
            return;
        }
        let public_keys = form.granted.iter();
        let public_keys =
            public_keys.filter_map(|env| PublicKey::from_string(&env.public_key).ok());
        let public_keys: Vec<_> = public_keys.collect();
        let readers = match &self.vault {
            Some((_, vault, _)) if form.editing => vault.list_accessors().unwrap_or_default(),
            _ => Vec::new(),
        };
        if !self.isolated
            && let Err(error) = profiles::check_new_readers(&readers, &public_keys)
        {
            self.show_error(error.to_string());
            return;
        }
        if form.editing {
            let new_path = form.dir.join(&file_name);
            let old_path = PathBuf::from(&form.path);
            if new_path != old_path {
                if new_path.exists() {
                    self.show_error(format!("File '{file_name}' already exists"));
                    return;
                }
                if let Err(error) = fs::rename(&old_path, &new_path) {
                    self.show_error(format!("Error renaming vault: {error}"));
                    return;
                }
            }
            let new_path_str = new_path.to_string_lossy().to_string();
            let Some((_, vault, _)) = self.vault.as_mut() else {
                return;
            };
            vault.set_path(&new_path_str);
            if let Err(error) = vault.update(&vault_name, &namespace, "", None) {
                self.show_error(format!("Error updating vault: {error}"));
                return;
            }
            if form.unlocked {
                let secret_key = if self.isolated {
                    Err("isolated mode".to_string())
                } else {
                    session::get_secret_key().map_err(|e| e.to_string())
                };
                match secret_key {
                    Ok(secret_key) => {
                        if let Err(error) = vault.unlock(&secret_key) {
                            self.show_error(format!("error editing vault: {error}"));
                            return;
                        }
                        let existing = vault
                            .list_accessors()
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|k| k.to_slv_string().ok())
                            .collect::<Vec<_>>();
                        let mut desired = Vec::new();
                        for env in &form.granted {
                            if let Ok(pk) = PublicKey::from_string(&env.public_key) {
                                desired.push((env.public_key.clone(), pk));
                            }
                        }
                        let share = |vault: &mut slv_core::vaults::Vault| {
                            let mut keys = desired.iter().map(|(_, key)| key);
                            keys.try_for_each(|key| vault.share(key).map(|_| ()))
                        };
                        if let Err(error) = share(vault) {
                            self.show_error(format!("error sharing vault: {error}"));
                            return;
                        }
                        let mut to_revoke = Vec::new();
                        for key_str in &existing {
                            if !desired.iter().any(|(k, _)| k == key_str)
                                && let Ok(pk) = PublicKey::from_string(key_str)
                            {
                                to_revoke.push(pk);
                            }
                        }
                        // An environment can have two keys here, and loses both of them at once. If
                        // only one was taken off the list, the other one gets access again.
                        if !to_revoke.is_empty()
                            && let Err(error) =
                                vault.revoke(&to_revoke, true).and_then(|_| share(vault))
                        {
                            self.show_error(format!("error revoking vault access: {error}"));
                            return;
                        }
                    }
                    Err(error) => {
                        self.show_error(format!("error editing vault: {error}"));
                        return;
                    }
                }
            }
            let Some((_, vault, _)) = self.vault.take() else {
                return;
            };
            self.open_vault_instance(
                vault,
                &new_path_str,
                &format!("Vault '{vault_name}' updated successfully at {new_path_str}"),
            );
            return;
        }
        let vault_path = form.dir.join(&file_name);
        if vault_path.exists() {
            self.show_error(format!("file already exists: {file_name}"));
            return;
        }
        match slv_core::vaults::Vault::new(
            vault_path.to_str().unwrap_or(""),
            &vault_name,
            &namespace,
            form.hash,
            form.pq,
            &public_keys,
        ) {
            Ok(vault) => {
                let path_str = vault_path.to_string_lossy().to_string();
                self.open_vault_instance(
                    vault,
                    &path_str,
                    &format!("Vault '{vault_name}' created successfully at {path_str}"),
                );
            }
            Err(error) => self.show_error(format!("Failed to create vault: {error}")),
        }
    }
}
