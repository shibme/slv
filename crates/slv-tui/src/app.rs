//! Application state, navigation, key handling, and page actions.

use crate::history::Past;
use crate::support::{clipboard, recent};
use crate::theme::{Palette, motion_enabled};
use slv_core::config;
use slv_core::crypto::{PublicKey, SecretKey};
use slv_core::environments::{Environment, SERVICE, USER};
use slv_core::envproviders;
use slv_core::notices;
use slv_core::profiles;
use slv_core::session;
use slv_core::vaults::{Vault, VaultItem};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Main,
    Vaults,
    VaultView,
    /// Everything that has happened to the vault, or to one of its secrets
    VaultHistory,
    /// What has changed with one commit
    VaultCommit,
    VaultEdit,
    VaultNew,
    Profiles,
    Environments,
    NewEnvironment,
    System,
    Help,
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::Main => "Main Menu",
            Page::Vaults => "Vault Management",
            Page::VaultView => "Vault Details",
            Page::VaultHistory => "Vault History",
            Page::VaultCommit => "Changes to the Vault",
            Page::VaultEdit => "Edit Vault",
            Page::VaultNew => "New Vault",
            Page::Profiles => "Profiles",
            Page::Environments => "Environments",
            Page::NewEnvironment => "New Environment",
            Page::System => "System",
            Page::Help => "Help",
        }
    }
}

/// Stands for every secret on the screen, whatever its length.
pub const CONCEALED: &str = "••••••••";

/// How long a secret stays readable after somebody has asked to see it.
pub const REVEAL_TIME: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Password,
    Checkbox,
    TextArea,
    Info,
}

#[derive(Clone, Debug)]
pub struct FormField {
    pub label: String,
    pub value: String,
    pub kind: FieldKind,
    pub disabled: bool,
    pub required: bool,
    pub placeholder: String,
    pub check_char: String,
    pub field_width: u16,
    /// The text is only readable while the user asks for it.
    pub secret: bool,
}

impl FormField {
    pub fn text(label: &str, value: &str) -> Self {
        Self {
            label: label.to_string(),
            value: value.to_string(),
            kind: FieldKind::Text,
            disabled: false,
            required: label.contains('*'),
            placeholder: String::new(),
            check_char: "X".to_string(),
            field_width: 40,
            secret: false,
        }
    }

    pub fn password(label: &str, value: &str) -> Self {
        Self {
            kind: FieldKind::Password,
            ..Self::text(label, value)
        }
    }

    pub fn textarea(label: &str, value: &str) -> Self {
        Self {
            kind: FieldKind::TextArea,
            ..Self::text(label, value)
        }
    }

    pub fn info(label: &str, text: &str) -> Self {
        Self {
            label: label.to_string(),
            value: text.to_string(),
            kind: FieldKind::Info,
            disabled: false,
            required: false,
            placeholder: String::new(),
            check_char: "X".to_string(),
            field_width: 40,
            secret: false,
        }
    }

    pub fn checkbox(label: &str, checked: bool) -> Self {
        Self {
            label: label.to_string(),
            value: if checked { "true" } else { "false" }.to_string(),
            kind: FieldKind::Checkbox,
            disabled: false,
            required: false,
            placeholder: String::new(),
            check_char: "X".to_string(),
            field_width: 40,
            secret: false,
        }
    }

    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    pub fn placeholder(mut self, placeholder: &str) -> Self {
        self.placeholder = placeholder.to_string();
        self
    }

    pub fn check_mark(mut self, mark: &str) -> Self {
        self.check_char = mark.to_string();
        self
    }

    pub fn width(mut self, width: u16) -> Self {
        self.field_width = width;
        self
    }

    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    /// The field as it may be drawn.
    pub fn on_screen(&self, revealed: bool) -> Self {
        let mut field = self.clone();
        if field.secret && !revealed {
            field.value = "•".repeat(field.value.chars().count());
        }
        field
    }

    pub fn as_bool(&self) -> bool {
        parse_yes_no(&self.value, false)
    }

    pub fn toggle(&mut self) {
        self.value = if self.as_bool() { "false" } else { "true" }.to_string();
    }

    pub fn append(&mut self, ch: char) {
        self.value.push(ch);
    }

    pub fn backspace(&mut self) {
        self.value.pop();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormKind {
    AddSecret,
    EditSecret,
    ImportSecrets,
    Unlock,
    EditVaultMetadata,
    GrantAccess,
    RevokeAccess,
    EditEnvironment,
    FilterVaults,
    FilterProfiles,
    FilterVaultItems,
    ExportVault,
    ExportItem,
    DerefFile,
    RefFile,
    RunVault,
    TransformK8s,
    GrantK8sAccess,
    NewProfileHttp,
    NewProfileGit,
    RenameVault,
    RecursiveSearch,
    EnvK8sView,
    ResetConfirm,
    SelfBinding,
}

#[derive(Clone, Debug)]
pub struct FormModal {
    pub kind: FormKind,
    pub title: String,
    pub fields: Vec<FormField>,
    pub buttons: Vec<String>,
    pub focus: usize,
    pub error: String,
}

impl FormModal {
    pub fn new(kind: FormKind, title: &str, fields: Vec<FormField>) -> Self {
        Self {
            kind,
            title: title.to_string(),
            fields,
            buttons: vec!["Cancel".to_string(), "Save".to_string()],
            focus: 0,
            error: String::new(),
        }
    }

    pub fn buttons(mut self, buttons: &[&str]) -> Self {
        self.buttons = buttons.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn total_items(&self) -> usize {
        self.fields.len() + self.buttons.len()
    }

    pub fn is_button(&self, idx: usize) -> bool {
        idx >= self.fields.len()
    }

    pub fn button_index(&self, idx: usize) -> Option<usize> {
        idx.checked_sub(self.fields.len())
    }

    pub fn current_field(&mut self) -> Option<&mut FormField> {
        let idx = self.focus;
        if idx < self.fields.len() {
            Some(&mut self.fields[idx])
        } else {
            None
        }
    }
}

type AppCallback = Box<dyn FnOnce(&mut App)>;
type OptionalAppCallback = Option<Box<dyn FnOnce(&mut App)>>;

pub struct ConfirmModal {
    pub title: String,
    pub message: String,
    pub buttons: Vec<String>,
    pub selected: usize,
    pub danger: bool,
    pub on_confirm: AppCallback,
    pub on_cancel: OptionalAppCallback,
}

pub struct TextModal {
    pub title: String,
    pub text: String,
    /// The text without its secrets, if it has any.
    pub concealed: Option<String>,
    pub scroll: usize,
    pub copyable: bool,
    pub focus_close: bool,
}

pub struct DetailsModal {
    pub title: String,
    pub lines: Vec<String>,
    pub value: String,
    pub secret: bool,
    pub scroll: usize,
    pub focus_value: bool,
}

pub struct ActionItem {
    pub label: String,
    pub description: String,
    pub danger: bool,
    pub action: Box<dyn FnOnce(&mut App)>,
}

pub struct ActionMenu {
    pub title: String,
    pub items: Vec<ActionItem>,
    pub selected: usize,
}

pub enum Overlay {
    Error(String),
    Info(String),
    Confirm(ConfirmModal),
    Form(FormModal),
    Text(TextModal),
    Details(DetailsModal),
    ActionMenu(ActionMenu),
}

#[derive(Clone, Debug)]
pub struct VaultEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub accessible: bool,
}

pub type VaultState = (String, Vault, Vec<(String, VaultItem)>);

#[derive(Clone, Debug)]
pub struct VaultItemView {
    pub name: String,
    pub plaintext: bool,
    pub kind: String,
    /// Empty while the vault is locked.
    pub value: String,
    /// The value must not be on the screen now.
    pub concealed: bool,
    pub error: bool,
    pub encrypted_at: Option<String>,
    pub hash: String,
}

impl VaultItemView {
    pub fn on_screen(&self) -> &str {
        if self.concealed {
            CONCEALED
        } else {
            &self.value
        }
    }
}

#[derive(Clone, Debug)]
pub struct AccessorEntry {
    pub key: String,
    pub kind: String,
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug)]
pub struct EnvEditState {
    pub field: String,
    pub value: String,
    pub focus: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvFocus {
    Session,
    SelfEnv,
    Search,
    Results,
    Details,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EnvView {
    List,
    Details(Environment),
    Eds(Environment),
}

#[derive(Clone, Debug)]
pub struct VaultSearchRow {
    pub label: String,
    pub secondary: String,
    pub env: Option<Environment>,
}

#[derive(Clone, Debug)]
pub struct VaultFormState {
    pub editing: bool,
    pub path: String,
    pub dir: PathBuf,
    pub name: String,
    pub file_name: String,
    pub namespace: String,
    pub config_field: usize,
    pub option_field: usize,
    pub hash: bool,
    pub pq: bool,
    pub access_query: String,
    pub search_results: Vec<VaultSearchRow>,
    pub granted: Vec<Environment>,
    pub share_with_self: bool,
    pub share_with_k8s: bool,
    pub k8s_env: Option<Environment>,
    /// The root environment was put on the list, where the user can take it off again.
    pub has_offered_root: bool,
    pub focus: usize,
    pub search_selected: usize,
    pub granted_selected: usize,
    pub unlocked: bool,
}

impl VaultFormState {
    pub fn focus_indices(&self) -> Vec<usize> {
        if self.editing {
            if self.unlocked {
                vec![0, 2, 3, 4, 5, 6, 7]
            } else {
                vec![0, 7]
            }
        } else {
            vec![0, 1, 2, 3, 4, 5, 6, 7]
        }
    }

    pub fn move_focus(&mut self, forward: bool) {
        let group = self.focus_indices();
        if group.is_empty() {
            return;
        }
        let pos = group.iter().position(|&x| x == self.focus).unwrap_or(0);
        let next = if forward {
            (pos + 1) % group.len()
        } else {
            (pos + group.len() - 1) % group.len()
        };
        self.focus = group[next];
    }
}

#[derive(Clone, Debug)]
pub struct NewEnvWizard {
    pub step: usize,
    pub provider_idx: usize,
    pub provider: String,
    pub env_type: String,
    pub name: String,
    pub email: String,
    pub tags: String,
    pub quantum_safe: bool,
    pub metadata_focus: usize,
    pub provider_fields: Vec<FormField>,
    pub provider_focus: usize,
    pub add_to_profile: bool,
    pub confirm_focus: usize,
    pub created: Option<Environment>,
    pub secret_key: Option<String>,
    pub result_selected: usize,
    pub result_buttons_focus: usize,
    pub result_field_focus: usize,
    pub result_focus_buttons: bool,
    pub previous_step: usize,
}

impl Default for NewEnvWizard {
    fn default() -> Self {
        Self {
            step: 0,
            provider_idx: 0,
            provider: String::new(),
            env_type: String::new(),
            name: String::new(),
            email: String::new(),
            tags: String::new(),
            quantum_safe: true,
            metadata_focus: 0,
            provider_fields: Vec::new(),
            provider_focus: 0,
            add_to_profile: false,
            confirm_focus: 0,
            created: None,
            secret_key: None,
            result_selected: 0,
            result_buttons_focus: 0,
            result_field_focus: 0,
            result_focus_buttons: false,
            previous_step: 0,
        }
    }
}

impl NewEnvWizard {
    pub fn providers() -> Vec<(&'static str, &'static str, &'static str)> {
        let mut out = Vec::new();
        out.push((
            "password",
            "Password (Self/User)",
            "Password-protected user environment",
        ));
        out.push((
            "direct",
            "Direct (Service)",
            "Self-managed service environment (secret key is returned in plaintext)",
        ));
        let names: &[(&str, &str, &str)] = &[
            ("aws", "AWS KMS (Service)", "AWS Key Management Service"),
            (
                "gcp",
                "GCP KMS (Service)",
                "Google Cloud Key Management Service",
            ),
            ("azure", "Azure Key Vault (Service)", "Azure Key Vault"),
        ];
        for (id, label, desc) in names {
            if envproviders::list_ids().contains(id) {
                out.push((*id, *label, *desc));
            }
        }
        out
    }
}

/// Ctrl+C ends SLV, wherever somebody is.
pub fn is_ctrl_c(key: ratatui::crossterm::event::KeyEvent) -> bool {
    use ratatui::crossterm::event::{KeyCode, KeyModifiers};
    key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL)
}

pub fn parse_yes_no(value: &str, default: bool) -> bool {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "y" | "1" => true,
        "false" | "no" | "n" | "0" => false,
        _ => default,
    }
}

pub fn expand_path(path: &str) -> String {
    let trimmed = path.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return format!("{home}/{rest}");
    }
    if trimmed == "~"
        && let Ok(home) = std::env::var("HOME")
    {
        return home;
    }
    trimmed.to_string()
}

pub struct PendingCommand {
    pub program: String,
    pub args: Vec<String>,
    pub envs: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

pub struct App {
    pub page: Page,
    pub history: Vec<Page>,
    pub should_quit: bool,
    pub message: String,
    pub is_error: bool,
    pub message_at: Option<Instant>,
    pub overlay: Option<Overlay>,
    /// How many questions and messages there were
    dialogs: usize,

    pub palette: Palette,
    pub motion_enabled: bool,
    pub pulse_started: Instant,
    pub show_splash: bool,
    pub splash_started: Instant,
    pub main_started: Instant,
    pub pending_command: Option<PendingCommand>,
    unread_notices: Vec<String>,
    /// Tests don't use the environment and the profiles of this computer. Some bring their own key.
    pub isolated: bool,
    pub isolated_key: Option<SecretKey>,

    pub recent: Vec<String>,
    pub recent_file: Option<PathBuf>,
    pub main_selected: usize,

    pub cwd: PathBuf,
    pub vault_dirs: Vec<VaultEntry>,
    pub vault_files: Vec<VaultEntry>,
    pub vault_dir_selected: usize,
    pub vault_file_selected: usize,
    pub vault_focus: usize,
    pub vault_filter: String,
    pub vault_display_dir: PathBuf,

    pub vault: Option<VaultState>,
    pub vault_view_focus: usize,
    pub vault_detail_selected: usize,
    pub vault_accessor_selected: usize,
    pub vault_item_selected: usize,
    pub vault_items_have_selection: bool,
    pub vault_item_filter: String,
    /// The user has locked the vault. It stays that way until the user unlocks it.
    pub vault_kept_locked: bool,
    /// Since when the selected secret is readable. All others are concealed.
    pub revealed_at: Option<Instant>,
    pub past: Past,

    pub vault_form: Option<VaultFormState>,
    pub vault_form_interacted: bool,
    pub vault_form_help_active: bool,
    pub vault_form_help_focus: usize,

    pub profile_list: Vec<String>,
    pub profile_selected: usize,
    pub profile_filter: String,
    cached_active_profile: Option<String>,
    cached_profile_count: Option<usize>,
    cached_session_environment: Option<Environment>,
    cached_self_environment: Option<Environment>,
    cached_vault_accessors: Vec<AccessorEntry>,

    pub env_focus: EnvFocus,
    pub env_query: String,
    pub env_list: Vec<Environment>,
    pub env_selected: usize,
    pub env_view: EnvView,
    pub env_details_selected: usize,
    pub env_session_selected: usize,
    pub env_self_selected: usize,
    pub env_placeholder: Option<(String, String)>,
    pub env_edit: Option<EnvEditState>,

    pub env_wizard: NewEnvWizard,
    pub pending_self_env: Option<Environment>,

    pub system_selected: usize,
    pub help_scroll: usize,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    fn build(recent_file: Option<PathBuf>, isolated: bool) -> Self {
        let palette = if isolated {
            // Tests use an isolated palette matching NO_COLOR if set by the process.
            Palette::from_env()
        } else {
            Palette::from_env()
        };
        let mut app = Self {
            page: Page::Main,
            history: Vec::new(),
            should_quit: false,
            message: String::new(),
            is_error: false,
            message_at: None,
            overlay: None,
            dialogs: 0,
            palette,
            motion_enabled: motion_enabled(),
            pulse_started: Instant::now(),
            show_splash: true,
            splash_started: Instant::now(),
            main_started: Instant::now(),
            pending_command: None,
            unread_notices: Vec::new(),
            isolated,
            isolated_key: None,
            recent: Vec::new(),
            recent_file: recent_file.clone(),
            main_selected: 0,
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            vault_dirs: Vec::new(),
            vault_files: Vec::new(),
            vault_dir_selected: 0,
            vault_file_selected: 0,
            vault_focus: 0,
            vault_filter: String::new(),
            vault_display_dir: PathBuf::new(),
            vault: None,
            vault_view_focus: 0,
            vault_detail_selected: 1,
            vault_accessor_selected: 0,
            vault_item_selected: 1,
            vault_items_have_selection: false,
            vault_item_filter: String::new(),
            vault_kept_locked: false,
            revealed_at: None,
            past: Past::default(),
            vault_form: None,
            vault_form_interacted: false,
            vault_form_help_active: false,
            vault_form_help_focus: 0,
            profile_list: Vec::new(),
            profile_selected: 0,
            profile_filter: String::new(),
            cached_active_profile: None,
            cached_profile_count: None,
            cached_session_environment: None,
            cached_self_environment: None,
            cached_vault_accessors: Vec::new(),
            env_focus: EnvFocus::Results,
            env_query: String::new(),
            env_list: Vec::new(),
            env_selected: 0,
            env_view: EnvView::List,
            env_details_selected: 0,
            env_session_selected: 0,
            env_self_selected: 0,
            env_placeholder: None,
            env_edit: None,
            env_wizard: NewEnvWizard::default(),
            pending_self_env: None,
            system_selected: 0,
            help_scroll: 0,
        };
        app.recent = recent_file
            .as_ref()
            .map(|p| recent::load_from(p))
            .unwrap_or_default();
        app.refresh_ui_context();
        app
    }

    pub fn new() -> Self {
        let recent_file = recent::default_path();
        Self::build(recent_file, false)
    }

    #[cfg(test)]
    pub fn new_without_splash() -> Self {
        let mut app = Self::build(None, true);
        app.show_splash = false;
        app
    }

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.is_error = false;
        self.message_at = Some(Instant::now());
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.is_error = true;
        self.message_at = Some(Instant::now());
    }

    pub(crate) fn show_dialog(&mut self, dialog: Overlay) {
        self.dialogs += 1;
        self.overlay = Some(dialog);
    }

    /// The question or message in front of everything else. Each one has a number of its own.
    pub fn dialog_in_front(&self) -> Option<usize> {
        match self.overlay {
            None | Some(Overlay::ActionMenu(_) | Overlay::Form(_)) => None,
            Some(_) => Some(self.dialogs),
        }
    }

    pub fn show_error(&mut self, message: impl Into<String>) {
        self.show_dialog(Overlay::Error(message.into()));
    }

    pub fn show_info(&mut self, message: impl Into<String>) {
        self.show_dialog(Overlay::Info(message.into()));
    }

    pub fn show_text(&mut self, title: &str, text: impl Into<String>, copyable: bool) {
        self.revealed_at = None;
        self.show_dialog(Overlay::Text(TextModal {
            title: title.to_string(),
            text: text.into(),
            concealed: None,
            scroll: 0,
            copyable,
            focus_close: false,
        }));
    }

    /// Shows a text without its secrets, until the user asks for them.
    pub fn show_secret_text(&mut self, title: &str, text: String, concealed: String) {
        let concealed = (concealed != text).then_some(concealed);
        self.show_text(title, text, true);
        if let Some(Overlay::Text(modal)) = self.overlay.as_mut() {
            modal.concealed = concealed;
        }
    }

    fn show_environment(&mut self, title: &str, env: &Environment) {
        self.show_secret_text(
            title,
            format_env_details(env, true),
            format_env_details(env, false),
        );
    }

    pub fn show_details(&mut self, title: &str, lines: Vec<String>, value: String, secret: bool) {
        self.revealed_at = None;
        self.show_dialog(Overlay::Details(DetailsModal {
            title: title.to_string(),
            lines,
            value,
            secret,
            scroll: 0,
            focus_value: true,
        }));
    }

    pub fn show_confirm(
        &mut self,
        title: &str,
        message: impl Into<String>,
        confirm_label: &str,
        cancel_label: &str,
        danger: bool,
        on_confirm: impl FnOnce(&mut App) + 'static,
    ) {
        self.show_dialog(Overlay::Confirm(ConfirmModal {
            title: title.to_string(),
            message: message.into(),
            buttons: vec![cancel_label.to_string(), confirm_label.to_string()],
            selected: 0,
            danger,
            on_confirm: Box::new(on_confirm),
            on_cancel: None,
        }));
    }

    pub fn show_action_menu(&mut self, title: &str, items: Vec<ActionItem>) {
        self.overlay = Some(Overlay::ActionMenu(ActionMenu {
            title: title.to_string(),
            items,
            selected: 0,
        }));
    }

    pub fn show_form(&mut self, form: FormModal) {
        self.revealed_at = None;
        self.overlay = Some(Overlay::Form(form));
    }

    /// The key that opens vaults.
    pub(crate) fn secret_key(&self) -> Result<SecretKey, String> {
        if self.isolated {
            return self.isolated_key.clone().ok_or("isolated mode".to_string());
        }
        session::get_secret_key().map_err(|error| error.to_string())
    }

    pub fn is_revealed(&self) -> bool {
        self.revealed_at.is_some()
    }

    pub(crate) fn toggle_reveal(&mut self) {
        self.revealed_at = match self.revealed_at {
            Some(_) => None,
            None => Some(Instant::now()),
        };
    }

    /// Reading, typing and copying keep a secret on the screen. Everything else conceals it.
    fn keeps_revealed(&self, key: ratatui::crossterm::event::KeyEvent) -> bool {
        use ratatui::crossterm::event::KeyCode;
        let reading = matches!(key.code, KeyCode::Char('x' | 'X' | 'c' | 'C'));
        let scrolling = matches!(
            key.code,
            KeyCode::Up
                | KeyCode::Down
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Char('j' | 'k')
        );
        match self.overlay {
            Some(Overlay::Form(_)) => true,
            Some(Overlay::Text(_) | Overlay::Details(_)) => reading || scrolling,
            _ => reading,
        }
    }

    pub fn tick(&mut self) {
        self.receive_history();
        self.unread_notices.extend(notices::take());
        // One after another, and only when nothing else needs an answer.
        if self.overlay.is_none() && !self.show_splash && !self.unread_notices.is_empty() {
            let notice = self.unread_notices.remove(0);
            self.show_info(format!("Please note: {notice}"));
        }
        if self
            .revealed_at
            .is_some_and(|since| since.elapsed() > REVEAL_TIME)
        {
            self.revealed_at = None;
        }
        let splash_duration = if self.motion_enabled { 976 } else { 400 };
        if self.show_splash
            && self.splash_started.elapsed() > Duration::from_millis(splash_duration)
        {
            self.show_splash = false;
            self.main_started = Instant::now();
        }
        if let Some(at) = self.message_at
            && at.elapsed() > Duration::from_secs(4)
            && self.overlay.is_none()
        {
            self.message.clear();
            self.is_error = false;
            self.message_at = None;
        }
    }

    pub fn page_route_name(&self) -> &'static str {
        match self.page {
            Page::Main => "main",
            Page::Vaults => "vaults",
            Page::VaultView => "vault-details",
            Page::VaultHistory => "vault-history",
            Page::VaultCommit => "vault-commit",
            Page::VaultEdit => "vault-edit",
            Page::VaultNew => "new-vault",
            Page::Profiles => "profiles",
            Page::Environments => "environments",
            Page::NewEnvironment => "environments_new",
            Page::System => "system",
            Page::Help => "help",
        }
    }

    pub fn page_title(&self) -> String {
        match self.page {
            Page::Main => "Main Menu".to_string(),
            Page::Vaults => format!("Vaults › {}", self.cwd.display()),
            Page::VaultView => {
                if let Some((path, vault, _)) = &self.vault {
                    let name = Path::new(path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "vault".to_string());
                    let state = if vault.is_locked() {
                        "LOCKED"
                    } else {
                        "UNLOCKED"
                    };
                    format!("Vaults › {name} [{state}]")
                } else {
                    "Vault Details".to_string()
                }
            }
            Page::VaultHistory | Page::VaultCommit => {
                let path = self.vault.as_ref().map_or("", |(path, ..)| path);
                let name = Path::new(path).file_name().unwrap_or_default();
                let name = name.to_string_lossy();
                format!("Vaults › {name} › {}", self.history_title())
            }
            Page::VaultEdit => {
                let path = self
                    .vault_form
                    .as_ref()
                    .map(|f| f.path.clone())
                    .unwrap_or_default();
                format!("Edit Vault at {path}")
            }
            Page::VaultNew => {
                let dir = self
                    .vault_form
                    .as_ref()
                    .map(|f| f.dir.display().to_string())
                    .unwrap_or_else(|| self.cwd.display().to_string());
                format!("New Vault at {dir}")
            }
            Page::Profiles => "Profiles".to_string(),
            Page::Environments => "Environments".to_string(),
            Page::NewEnvironment => "New Environment".to_string(),
            Page::System => "System".to_string(),
            Page::Help => "Help".to_string(),
        }
    }

    pub(crate) fn reveal_hint(&self) -> &'static str {
        if self.is_revealed() {
            "x: Hide"
        } else {
            "x: Show"
        }
    }

    pub fn status_help(&self) -> String {
        match self.page {
            Page::Main => "Main Menu: ↑/↓ Navigate | Enter: Select | v: Vaults | p: Profiles | e: Environments | s: System | h: Help | ?: Help".to_string(),
            Page::Vaults => {
                if self.vault_focus == 0 {
                    "Directories: ↑/↓ Navigate | Enter/→: Open | Backspace/←: Parent | Tab: Files | a: New vault | r: Refresh | m: Actions".to_string()
                } else {
                    "Vault Files: ↑/↓ Navigate | Enter: Open | e: Edit | d: Delete | a: New | /: Filter | r: Refresh | m: Actions".to_string()
                }
            }
            Page::VaultView => {
                let locked = self.vault.as_ref().is_some_and(|(_, v, _)| v.is_locked());
                let lock_action = if locked { "Unlock" } else { "Lock" };
                let history = if self.past.is_known() {
                    " | h: History"
                } else {
                    ""
                };
                // The line has to fit into a terminal with 120 columns.
                let reveal = if locked {
                    String::new()
                } else {
                    format!(" | {}", self.reveal_hint())
                };
                match self.vault_view_focus {
                    0 => format!("Vault: ↑/↓ Navigate | Tab: Next | l: {lock_action} | r: Reload | e: Edit vault{history} | m: Actions"),
                    1 => format!("Accessors: ↑/↓ Navigate | Enter: Details | Tab: Next | l: {lock_action} | r: Reload | e: Edit vault{history} | m: Actions"),
                    _ => format!("Items: Enter: View{reveal} | c: Copy | a: Add | e: Edit | d: Delete{history} | /: Filter | l: {lock_action} | m: Actions"),
                }
            }
            Page::VaultHistory | Page::VaultCommit => self.history_help(),
            Page::VaultEdit => {
                let unlocked = self.vault_form.as_ref().is_some_and(|f| f.unlocked);
                if !self.vault_form_help_active {
                    if unlocked {
                        "Tab: Navigate forms | Esc: Back | Ctrl+C: Quit | Vault Unlocked - Full Access".to_string()
                    } else {
                        "Tab: Navigate forms | Esc: Back | Ctrl+C: Quit | Vault Locked - Limited Access".to_string()
                    }
                } else {
                    match self.vault_form_help_focus {
                        0 => "Vault Config (Read-Only): ↑/↓: Navigate fields | Tab: Next section".to_string(),
                        2 => "Grant Access: Type to search | Enter: Add environment | ↓: View results | Tab: Next section".to_string(),
                        3 => "Share With Self: Space: Toggle checkbox | Tab: Next section".to_string(),
                        4 => "Share With K8s: Space: Toggle checkbox | Tab: Next section".to_string(),
                        5 => "Search Results: ↑/↓: Navigate | Enter: Add to granted access | Tab: Next section".to_string(),
                        6 => "Granted Access: ↑/↓ Navigate | d: Remove | Tab: Next section".to_string(),
                        _ => {
                            if unlocked {
                                "Submit: Enter: Update vault | Ctrl+S: Update vault | Tab: Previous section".to_string()
                            } else {
                                "Submit (Locked): No access to update vault | Tab: Previous section".to_string()
                            }
                        }
                    }
                }
            }
            Page::VaultNew => match self.vault_form_help_focus {
                0 => "Vault Config: ↑/↓: Navigate fields | Tab: Next section | Enter: Select field".to_string(),
                1 => "Options: ↑/↓: Navigate fields | Space: Toggle checkbox | Tab: Next section".to_string(),
                2 => "Grant Access: Type to search | Enter: Add environment | ↓: View results | Tab: Next section".to_string(),
                3 => "Share With Self: Space: Toggle checkbox | Tab: Next section".to_string(),
                4 => "Share With K8s: Space: Toggle checkbox | Tab: Next section".to_string(),
                5 => "Search Results: ↑/↓: Navigate | Enter: Add to granted access | Tab: Next section".to_string(),
                6 => "Granted Access: ↑/↓ Navigate | d: Remove | Tab: Next section".to_string(),
                _ => "Submit: Enter: Create vault | Ctrl+S: Create vault | Tab: Previous section".to_string(),
            },
            Page::Profiles => "Profiles: ↑/↓ Navigate | Enter: Activate | a: New | s: Sync | d: Delete | r: Refresh | c: Copy | /: Filter | m: Actions | Esc: Back".to_string(),
            Page::Environments => {
                if let Some(edit) = &self.env_edit {
                    return format!(
                        "Editing {} | Tab: Navigate | Cancel: Cancel | Push to Profile: Save to remote profile | Save Locally: Save in this session only",
                        edit.field
                    );
                }
                let reveal = |env: &Environment| {
                    if env.binding.is_empty() {
                        String::new()
                    } else {
                        format!(" | {} secrets", self.reveal_hint())
                    }
                };
                let top = match self.env_focus {
                    EnvFocus::Session => Some(("Session", self.session_environment())),
                    EnvFocus::SelfEnv => Some(("Self", self.self_environment())),
                    _ => None,
                };
                if let Some((title, env)) = top {
                    let reveal = env.as_ref().map(reveal).unwrap_or_default();
                    return format!("{title} Environment: ↑↓ Navigate{reveal} | c: Copy field | a: New environment | Tab: Switch");
                }
                match (&self.env_view, self.env_focus) {
                    (EnvView::List, EnvFocus::Search) => "Search Environments: Type to search (name, email, tag, public key or EDS)".to_string(),
                    (EnvView::List, _) => "Environments: ↑↓ Navigate | Enter: Details | a: New | e: Edit | d: Delete | c: Copy key | /: Search | r: Refresh | m: Actions | Tab: Switch".to_string(),
                    (EnvView::Details(env), _) => format!("Environment: ↑↓ Navigate{} | Enter: Edit field | e: Edit all | d: Delete | c: Copy | m: Actions | Backspace: Back | Tab: Switch", reveal(env)),
                    (EnvView::Eds(env), _) => format!("Environment from EDS: ↑↓ Navigate{} | c: Copy | a: Add to profile | m: Actions | /: Search | Tab: Switch", reveal(env)),
                }
            }
            Page::NewEnvironment => match self.env_wizard.step {
                0 => "Select Provider: ↑/↓: Navigate list | Enter: Select | Tab: Switch to Cancel | Esc: Cancel".to_string(),
                1 => "Environment Metadata: Tab: Next field | Enter: Submit | Ctrl+S: Submit | Esc: Back".to_string(),
                2 => "Provider Configuration: Tab: Next field | Enter: Submit | Ctrl+S: Submit | Esc: Back".to_string(),
                3 => "Review Environment: Tab: Navigate | Enter: Create | Ctrl+S: Create | Esc: Back".to_string(),
                _ => format!("Environment Created: ↑/↓: Navigate table | {} secrets | c: Copy field | Tab: To buttons | Shift+Tab: To table", self.reveal_hint()),
            },
            Page::System => "System: ↑/↓ Navigate | Enter: Run action | r: Refresh | c: Copy info | Esc: Back".to_string(),
            Page::Help => "Help - Press ESC to go back".to_string(),
        }
    }

    pub fn navigate(&mut self, page: Page) {
        if self.page != page {
            self.history.push(self.page);
        }
        self.enter_page(page, true);
    }

    pub fn navigate_replace(&mut self, page: Page) {
        self.enter_page(page, true);
    }

    fn enter_page(&mut self, page: Page, clear_msg: bool) {
        let before = std::mem::replace(&mut self.page, page);
        self.overlay = None;
        if clear_msg {
            self.message.clear();
            self.is_error = false;
            self.message_at = None;
        }
        match page {
            Page::Vaults => {
                self.vault_focus = 0;
                self.refresh_vault_browser();
            }
            // Whoever has looked at the history of a secret goes on with that one.
            Page::VaultView if before == Page::VaultHistory => {}
            Page::VaultView => {
                self.vault_view_focus = 0;
                self.vault_detail_selected = 1;
                self.vault_accessor_selected = 0;
                self.vault_item_selected = 1;
                self.vault_items_have_selection = false;
            }
            Page::Profiles => self.reload_profiles(),
            Page::Environments => {
                self.env_view = EnvView::List;
                self.env_edit = None;
                self.env_focus = EnvFocus::Results;
                self.env_query.clear();
                self.env_placeholder = None;
                self.env_details_selected = 0;
                self.env_session_selected = 0;
                self.env_self_selected = 0;
                self.reload_environments();
            }
            Page::NewEnvironment => {
                self.env_wizard = NewEnvWizard::default();
            }
            Page::VaultNew => {
                self.vault_form_interacted = false;
                self.vault_form_help_active = true;
                self.vault_form_help_focus = 0;
                self.vault_form = Some(VaultFormState {
                    editing: false,
                    path: String::new(),
                    dir: self.cwd.clone(),
                    name: String::new(),
                    file_name: String::new(),
                    namespace: String::new(),
                    config_field: 0,
                    option_field: 0,
                    hash: false,
                    pq: true,
                    access_query: String::new(),
                    search_results: Vec::new(),
                    granted: Vec::new(),
                    share_with_self: false,
                    share_with_k8s: false,
                    k8s_env: None,
                    has_offered_root: false,
                    focus: 0,
                    search_selected: 0,
                    granted_selected: 0,
                    unlocked: true,
                });
            }
            Page::VaultEdit | Page::VaultHistory | Page::VaultCommit => {}
            Page::System => {}
            Page::Help => self.help_scroll = 0,
            Page::Main => {
                self.main_started = Instant::now();
            }
        }
        self.refresh_ui_context();
    }

    pub fn go_back(&mut self) {
        if self.page == Page::Main {
            self.should_quit = true;
            return;
        }
        let prev = self.history.pop().unwrap_or(Page::Main);
        self.enter_page(prev, true);
    }

    pub fn refresh_current_vault(&mut self, path: &str) {
        match Vault::open(path) {
            Ok(mut vault) => {
                if vault.is_locked()
                    && !self.vault_kept_locked
                    && let Ok(key) = self.secret_key()
                {
                    let _ = vault.unlock(&key);
                }
                let mut items = vault
                    .get_all_items()
                    .map(|map| map.into_iter().collect::<Vec<_>>())
                    .unwrap_or_default();
                items.sort_by(|a, b| a.0.cmp(&b.0));
                let len = items.len();
                self.vault = Some((path.to_string(), vault, items));
                self.cached_vault_accessors = self.compute_vault_accessors();
                let max_row = len + 1;
                if self.vault_item_selected >= max_row {
                    self.vault_item_selected = max_row.saturating_sub(1);
                }
                self.read_history();
            }
            Err(error) => self.show_error(format!("Error reloading vault: {error}")),
        }
    }

    pub fn open_vault_instance(&mut self, vault: Vault, path: &str, success_message: &str) {
        self.vault_kept_locked = false;
        let mut items = vault
            .get_all_items()
            .map(|map| map.into_iter().collect::<Vec<_>>())
            .unwrap_or_default();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some(recent_file) = &self.recent_file {
            recent::add_to(recent_file, path);
            self.recent = recent::load_from(recent_file);
        }
        self.vault = Some((path.to_string(), vault, items));
        self.cached_vault_accessors = self.compute_vault_accessors();
        self.vault_view_focus = 0;
        self.vault_detail_selected = 1;
        self.vault_accessor_selected = 0;
        self.vault_item_selected = 1;
        self.vault_items_have_selection = false;
        self.vault_item_filter.clear();
        self.history = vec![Page::Vaults];
        self.page = Page::VaultView;
        self.overlay = None;
        self.message.clear();
        self.is_error = false;
        self.message_at = None;
        self.past = Past::default();
        self.read_history();
        self.show_info(format!("✅ Success: {success_message}"));
    }

    pub fn open_vault(&mut self, path: PathBuf) {
        self.vault_kept_locked = false;
        match Vault::open(path.to_str().unwrap_or("")) {
            Ok(mut vault) => {
                if vault.is_locked()
                    && let Ok(key) = self.secret_key()
                {
                    let _ = vault.unlock(&key);
                }
                let mut items = vault
                    .get_all_items()
                    .map(|map| map.into_iter().collect::<Vec<_>>())
                    .unwrap_or_default();
                items.sort_by(|a, b| a.0.cmp(&b.0));
                let path_str = path.to_string_lossy().into_owned();
                if let Some(recent_file) = &self.recent_file {
                    recent::add_to(recent_file, &path_str);
                    self.recent = recent::load_from(recent_file);
                }
                self.vault = Some((path_str, vault, items));
                self.cached_vault_accessors = self.compute_vault_accessors();
                self.vault_view_focus = 0;
                self.vault_detail_selected = 1;
                self.vault_accessor_selected = 0;
                self.vault_item_selected = 1;
                self.vault_items_have_selection = false;
                self.vault_item_filter.clear();
                if self.page != Page::Vaults && self.page != Page::Main {
                    self.history.push(Page::Vaults);
                } else {
                    self.history.push(self.page);
                }
                self.page = Page::VaultView;
                self.overlay = None;
                self.message.clear();
                self.is_error = false;
                self.past = Past::default();
                self.read_history();
            }
            Err(error) => self.show_error(format!("Error loading vault: {error}")),
        }
    }

    fn vault_accessible(&self, path: &Path) -> bool {
        let Ok(key) = self.secret_key() else {
            return false;
        };
        Vault::open(path.to_str().unwrap_or(""))
            .map(|v| v.is_accessible_by(&key))
            .unwrap_or(false)
    }

    pub fn refresh_vault_browser(&mut self) {
        self.vault_dirs.clear();
        self.vault_dirs.push(VaultEntry {
            name: ".".to_string(),
            path: self.cwd.clone(),
            is_dir: true,
            accessible: true,
        });
        match fs::read_dir(&self.cwd) {
            Ok(entries) => {
                let mut dirs: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.is_dir())
                    .filter(|p| {
                        !p.file_name()
                            .map(|n| n.to_string_lossy().starts_with('.'))
                            .unwrap_or(false)
                    })
                    .collect();
                dirs.sort();
                for path in dirs {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.vault_dirs.push(VaultEntry {
                        name,
                        path,
                        is_dir: true,
                        accessible: true,
                    });
                }
            }
            Err(error) => {
                self.set_error(format!("Error reading directory: {error}"));
            }
        }
        if self.vault_dir_selected >= self.vault_dirs.len() {
            self.vault_dir_selected = 0;
        }
        self.update_vault_files_for_displayed_dir();
    }

    pub fn displayed_directory(&self) -> PathBuf {
        self.vault_dirs
            .get(self.vault_dir_selected)
            .map(|e| e.path.clone())
            .unwrap_or_else(|| self.cwd.clone())
    }

    pub fn update_vault_files_for_displayed_dir(&mut self) {
        let dir = self.displayed_directory();
        self.vault_display_dir = dir.clone();
        self.vault_files.clear();
        if let Ok(entries) = fs::read_dir(&dir) {
            let mut files: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_file())
                .filter(|p| {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    name.ends_with(".slv.yaml") || name.ends_with(".slv.yml")
                })
                .collect();
            files.sort();
            let filter = self.vault_filter.to_lowercase();
            for path in files {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if !filter.is_empty() && !name.to_lowercase().contains(&filter) {
                    continue;
                }
                let accessible = self.vault_accessible(&path);
                self.vault_files.push(VaultEntry {
                    name,
                    path,
                    is_dir: false,
                    accessible,
                });
            }
        }
        if self.vault_file_selected >= self.vault_files.len() {
            self.vault_file_selected = 0;
        }
    }

    pub fn selected_vault_file(&self) -> Option<VaultEntry> {
        self.vault_files.get(self.vault_file_selected).cloned()
    }

    pub fn reload_profiles(&mut self) {
        if self.isolated {
            return;
        }
        let mut names = profiles::list().unwrap_or_default();
        names.sort();
        let needle = self.profile_filter.trim().to_lowercase();
        if !needle.is_empty() {
            names.retain(|n| n.to_lowercase().contains(&needle));
        }
        self.profile_list = names;
        if self.profile_selected >= self.profile_list.len() {
            self.profile_selected = 0;
        }
        self.refresh_ui_context();
    }

    /// Refresh data used by rendering (profile name, session/self environment)
    /// only on state transitions, never from the draw loop.
    pub fn refresh_ui_context(&mut self) {
        if self.isolated {
            self.cached_active_profile = None;
            self.cached_profile_count = None;
            self.cached_session_environment = None;
            self.cached_self_environment = None;
            self.cached_vault_accessors = self.compute_vault_accessors();
            return;
        }
        self.cached_active_profile = profiles::get_active_profile_name().ok();
        self.cached_profile_count = profiles::list().ok().map(|list| list.len());
        self.cached_session_environment = session::with_session(|s| s.env().ok().flatten())
            .ok()
            .flatten();
        self.cached_self_environment = Environment::get_self();
        self.cached_vault_accessors = self.compute_vault_accessors();
    }

    pub fn active_profile_name(&self) -> Option<String> {
        self.cached_active_profile.clone()
    }

    pub fn session_environment(&self) -> Option<Environment> {
        self.cached_session_environment.clone()
    }

    pub fn self_environment(&self) -> Option<Environment> {
        self.cached_self_environment.clone()
    }

    pub fn reload_environments(&mut self) {
        self.env_list.clear();
        if self.isolated {
            self.refresh_ui_context();
            return;
        }
        let profile = profiles::get_active_profile();
        let envs: Vec<Environment> = profile
            .ok()
            .and_then(|p| p.list_envs().ok())
            .unwrap_or_default();
        let mut sorted = envs;
        sorted.sort_by(|a, b| a.name.cmp(&b.name));
        self.env_list = sorted;
        self.apply_env_filter();
        self.refresh_ui_context();
    }

    pub fn apply_env_filter(&mut self) {
        self.env_placeholder = None;
        if self.isolated {
            self.env_list.clear();
            return;
        }
        let Some(profile) = profiles::get_active_profile().ok() else {
            self.env_list.clear();
            self.env_selected = 0;
            return;
        };
        let mut all = profile.list_envs().unwrap_or_default();
        let query = self.env_query.trim().to_string();
        if query.is_empty() {
            all.sort_by(|a, b| a.name.cmp(&b.name));
            self.env_list = all;
            if self.env_selected >= self.env_list.len() {
                self.env_selected = 0;
            }
            return;
        }
        let upper = query.to_ascii_uppercase();
        let mut matched: Vec<Environment> = if upper.starts_with("SLV_") && upper.contains("PK_") {
            all.into_iter().filter(|e| e.public_key == query).collect()
        } else {
            let q = query.to_lowercase();
            all.into_iter()
                .filter(|e| {
                    e.search(&q)
                        || e.public_key.to_lowercase().contains(&q)
                        || e.to_def_str(false)
                            .map(|eds| eds.to_lowercase().contains(&q))
                            .unwrap_or(false)
                })
                .collect()
        };
        matched.sort_by(|a, b| a.name.cmp(&b.name));
        if matched.is_empty() {
            if upper.starts_with("SLV_") && upper.contains("PK_") {
                self.env_placeholder = Some((
                    "❌ Environment not found".to_string(),
                    format!("No environment found with public key: {query}"),
                ));
            } else {
                self.env_placeholder = Some((
                    "No environments found".to_string(),
                    format!("No environments match: {query}"),
                ));
            }
        }
        self.env_list = matched;
        if self.env_selected >= self.env_list.len() {
            self.env_selected = 0;
        }
    }

    pub fn selected_environment(&self) -> Option<Environment> {
        match &self.env_view {
            EnvView::Details(env) | EnvView::Eds(env) => Some(env.clone()),
            EnvView::List => self.env_list.get(self.env_selected).cloned(),
        }
    }

    fn reset_env_search_view(&mut self) {
        self.env_view = EnvView::List;
        self.env_details_selected = 0;
        self.apply_env_filter();
    }

    fn env_focus_group(&self) -> Vec<EnvFocus> {
        let has_session = self.session_environment().is_some();
        let has_self = !self.isolated && Environment::get_self().is_some();
        let mut group = Vec::new();
        if has_session {
            group.push(EnvFocus::Session);
        }
        if has_self {
            group.push(EnvFocus::SelfEnv);
        }
        match self.env_view {
            EnvView::List => {
                group.push(EnvFocus::Search);
                group.push(EnvFocus::Results);
            }
            EnvView::Eds(_) => {
                group.push(EnvFocus::Search);
                group.push(EnvFocus::Details);
            }
            EnvView::Details(_) => {
                group.push(EnvFocus::Details);
            }
        }
        group
    }

    fn shift_env_focus(&mut self, forward: bool) {
        let group = self.env_focus_group();
        if group.is_empty() {
            return;
        }
        let current = group
            .iter()
            .position(|focus| *focus == self.env_focus)
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % group.len()
        } else {
            (current + group.len() - 1) % group.len()
        };
        self.env_focus = group[next];
    }

    fn focus_env_search(&mut self) {
        if !matches!(self.env_view, EnvView::List) {
            self.env_view = EnvView::List;
            self.env_placeholder = None;
            self.env_selected = 0;
            if self.isolated {
                self.env_list.clear();
            } else {
                let mut all = profiles::get_active_profile()
                    .ok()
                    .and_then(|p| p.list_envs().ok())
                    .unwrap_or_default();
                all.sort_by(|a, b| a.name.cmp(&b.name));
                self.env_list = all;
            }
        }
        self.env_focus = EnvFocus::Search;
    }

    fn is_typing_focus(&self) -> bool {
        match self.page {
            Page::VaultEdit | Page::VaultNew => true,
            Page::VaultView => false,
            Page::Vaults => false,
            Page::Environments => self.env_edit.is_some() || self.env_focus == EnvFocus::Search,
            Page::NewEnvironment => match self.env_wizard.step {
                1..=3 => true,
                0 => self.env_wizard.provider_idx >= NewEnvWizard::providers().len(),
                4 => self.env_wizard.result_focus_buttons,
                _ => false,
            },
            _ => false,
        }
    }

    pub fn handle_key(&mut self, mut key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyModifiers;
        // Windows reports AltGr as Ctrl and Alt. Whoever types an `@` with it means just that.
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        if key.modifiers.contains(alt_gr) {
            key.modifiers.remove(alt_gr);
        }
        self.revealed_at = if self.keeps_revealed(key) {
            // Somebody who reads on or types is still there, so the time starts again.
            self.revealed_at.map(|_| Instant::now())
        } else {
            None
        };
        let had_overlay = self.overlay.is_some();
        self.route_key(key);
        if had_overlay != self.overlay.is_some() {
            self.revealed_at = None;
        }
    }

    fn route_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::{KeyCode, KeyModifiers};
        if is_ctrl_c(key) {
            self.should_quit = true;
            return;
        }
        if self.show_splash {
            if key.code != KeyCode::Null || key.modifiers != KeyModifiers::NONE {
                self.show_splash = false;
            }
            return;
        }
        if self.overlay.is_some() {
            self.handle_overlay_key(key);
            return;
        }
        if self.motion_enabled {
            self.pulse_started = Instant::now();
        }
        if key.code == KeyCode::F(1) {
            self.navigate(Page::Help);
            return;
        }
        if let KeyCode::Char(letter) = key.code
            && key.modifiers.contains(KeyModifiers::CONTROL)
        {
            let is_form = matches!(
                self.page,
                Page::VaultEdit | Page::VaultNew | Page::NewEnvironment
            );
            match letter.to_ascii_lowercase() {
                's' if is_form => {}
                'v' if is_form => {
                    self.type_text(&clipboard::read().unwrap_or_default());
                    return;
                }
                // `Ctrl+D` must not do what `d` does, and it is no part of a name either.
                _ => return,
            }
        }
        let typing = self.is_typing_focus();
        if !typing && key.code == KeyCode::Char('?') {
            self.show_context_help();
            return;
        }
        if !typing {
            if matches!(key.code, KeyCode::Char('1')) {
                self.navigate(Page::Vaults);
                return;
            }
            if matches!(key.code, KeyCode::Char('2')) {
                self.navigate(Page::Profiles);
                return;
            }
            if matches!(key.code, KeyCode::Char('3')) {
                self.navigate(Page::Environments);
                return;
            }
            if matches!(key.code, KeyCode::Char('4')) {
                self.navigate(Page::System);
                return;
            }
            if matches!(key.code, KeyCode::Char('5')) {
                self.navigate(Page::Help);
                return;
            }
            if matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q')) {
                // q is handled by the active page so text fields and lists keep
                // their contextual behavior; non-main pages mirror global back.
                match self.page {
                    Page::Main => self.handle_main_key(key),
                    _ => self.go_back(),
                }
                return;
            }
        }
        match self.page {
            Page::Main => self.handle_main_key(key),
            Page::Vaults => self.handle_vaults_key(key),
            Page::VaultView => self.handle_vault_view_key(key),
            Page::VaultHistory => self.handle_history_key(key),
            Page::VaultCommit => self.handle_commit_key(key),
            Page::VaultEdit | Page::VaultNew => self.handle_vault_form_key(key),
            Page::Profiles => self.handle_profiles_key(key),
            Page::Environments => self.handle_envs_key(key),
            Page::NewEnvironment => self.handle_new_env_key(key),
            Page::System => self.handle_system_key(key),
            Page::Help => self.handle_help_key(key),
        }
    }

    /// Puts what somebody has pasted into the current field. If there is none, nothing happens,
    /// because letters are shortcuts elsewhere.
    pub fn paste(&mut self, text: &str) {
        // Most terminals send a line break like the key Enter does.
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        match self.overlay.as_mut() {
            None => self.type_text(&text),
            Some(Overlay::Form(form)) => {
                if let Some(field) = form.current_field()
                    && !field.disabled
                    && field.kind != FieldKind::Checkbox
                {
                    let has_lines = field.kind == FieldKind::TextArea;
                    let fits = |ch: &char| !ch.is_control() || has_lines && "\n\t".contains(*ch);
                    field.value.extend(text.chars().filter(fits));
                }
            }
            Some(_) => {}
        }
    }

    /// Puts a text into the current field of a page, as if somebody had typed it.
    pub fn type_text(&mut self, text: &str) {
        let is_text_field = match self.page {
            Page::VaultEdit | Page::VaultNew => {
                let form = self.vault_form.as_ref();
                form.is_some_and(|form| matches!(form.focus, 0 | 2))
            }
            Page::NewEnvironment => match self.env_wizard.step {
                1 => self.env_wizard.metadata_focus < 3,
                2 => self.env_wizard.provider_focus < self.env_wizard.provider_fields.len(),
                _ => false,
            },
            Page::Environments => match &self.env_edit {
                Some(edit) => edit.focus == 0,
                None => self.env_focus == EnvFocus::Search,
            },
            _ => false,
        };
        if is_text_field {
            for ch in text.chars().filter(|ch| !ch.is_control()) {
                self.route_key(ratatui::crossterm::event::KeyCode::Char(ch).into());
            }
        }
    }

    fn handle_overlay_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::{KeyCode, KeyModifiers};
        let Some(overlay) = self.overlay.as_mut() else {
            return;
        };
        match overlay {
            Overlay::Error(_) | Overlay::Info(_) => {
                if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
                    self.overlay = None;
                }
            }
            Overlay::Confirm(confirm) => match key.code {
                KeyCode::Esc | KeyCode::Char('n' | 'N') => {
                    let cancel = confirm.on_cancel.take();
                    self.overlay = None;
                    if let Some(cb) = cancel {
                        cb(self);
                    }
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                    if confirm.buttons.len() > 1 {
                        confirm.selected = (confirm.selected + 1) % confirm.buttons.len();
                    } else {
                        confirm.selected = 0;
                    }
                }
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    confirm.selected = confirm.buttons.len().saturating_sub(1);
                    let Some(Overlay::Confirm(confirm)) = self.overlay.take() else {
                        return;
                    };
                    (confirm.on_confirm)(self);
                }
                KeyCode::Enter => {
                    let action_index = confirm.selected;
                    let confirm_count = confirm.buttons.len().saturating_sub(1);
                    let is_confirm = action_index == confirm_count;
                    let Some(Overlay::Confirm(confirm)) = self.overlay.take() else {
                        return;
                    };
                    if is_confirm {
                        (confirm.on_confirm)(self);
                    } else if let Some(cancel) = confirm.on_cancel {
                        cancel(self);
                    }
                }
                _ => {}
            },
            Overlay::Text(modal) => match key.code {
                KeyCode::Esc => self.overlay = None,
                KeyCode::Enter if modal.focus_close => self.overlay = None,
                KeyCode::Tab => modal.focus_close = true,
                KeyCode::BackTab => modal.focus_close = false,
                KeyCode::Up | KeyCode::Char('k') if !modal.focus_close => {
                    modal.scroll = modal.scroll.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') if !modal.focus_close => modal.scroll += 1,
                KeyCode::PageUp => modal.scroll = modal.scroll.saturating_sub(10),
                KeyCode::PageDown => modal.scroll += 10,
                KeyCode::Char('c') | KeyCode::Char('C') if modal.copyable && !modal.focus_close => {
                    let text = modal.text.clone();
                    clipboard::write(&text);
                    self.set_message("Copied to clipboard");
                }
                KeyCode::Char('x') | KeyCode::Char('X') if modal.concealed.is_some() => {
                    self.toggle_reveal()
                }
                _ => {}
            },
            Overlay::Details(modal) => match key.code {
                KeyCode::Esc => self.overlay = None,
                KeyCode::Enter if !modal.focus_value => self.overlay = None,
                KeyCode::Tab | KeyCode::BackTab => modal.focus_value = !modal.focus_value,
                KeyCode::Up | KeyCode::Char('k') if modal.focus_value => {
                    modal.scroll = modal.scroll.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') if modal.focus_value => modal.scroll += 1,
                KeyCode::PageUp => modal.scroll = modal.scroll.saturating_sub(10),
                KeyCode::PageDown => modal.scroll += 10,
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    let text = modal.value.clone();
                    clipboard::write(&text);
                    self.set_message("Copied to clipboard");
                }
                KeyCode::Char('x') | KeyCode::Char('X') if modal.secret => self.toggle_reveal(),
                _ => {}
            },
            Overlay::ActionMenu(menu) => match key.code {
                KeyCode::Esc => self.overlay = None,
                KeyCode::Up | KeyCode::Char('k') => {
                    if menu.selected == 0 && !menu.items.is_empty() {
                        menu.selected = menu.items.len() - 1;
                    } else {
                        menu.selected = menu.selected.saturating_sub(1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if menu.selected + 1 < menu.items.len() {
                        menu.selected += 1;
                    } else if !menu.items.is_empty() {
                        menu.selected = 0;
                    }
                }
                KeyCode::Home => menu.selected = 0,
                KeyCode::End => menu.selected = menu.items.len().saturating_sub(1),
                KeyCode::Enter => {
                    let Some(Overlay::ActionMenu(menu)) = self.overlay.take() else {
                        return;
                    };
                    if let Some(item) = menu.items.into_iter().nth(menu.selected) {
                        (item.action)(self);
                    }
                }
                _ => {}
            },
            Overlay::Form(form) => {
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(key.code, KeyCode::Char('x') | KeyCode::Char('X'))
                {
                    if form.fields.iter().any(|field| field.secret) {
                        self.toggle_reveal();
                        self.load_current_value();
                    }
                    return;
                }
                let mut close_cancel = false;
                let mut submit = false;
                let mut accept_text = false;
                if let Some(Overlay::Form(form)) = self.overlay.as_mut() {
                    match key.code {
                        KeyCode::Esc => close_cancel = true,
                        _ if key.modifiers.contains(KeyModifiers::CONTROL)
                            && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S')) =>
                        {
                            submit = true;
                        }
                        KeyCode::Tab | KeyCode::Down => {
                            if form.total_items() > 0 {
                                form.focus = (form.focus + 1) % form.total_items();
                            }
                        }
                        KeyCode::BackTab | KeyCode::Up => {
                            if form.total_items() > 0 {
                                form.focus =
                                    (form.focus + form.total_items() - 1) % form.total_items();
                            }
                        }
                        KeyCode::Left | KeyCode::Right => {
                            if form.is_button(form.focus) && !form.buttons.is_empty() {
                                let bi = form.button_index(form.focus).unwrap_or(0);
                                let next = if key.code == KeyCode::Right {
                                    (bi + 1) % form.buttons.len()
                                } else {
                                    (bi + form.buttons.len() - 1) % form.buttons.len()
                                };
                                form.focus = form.fields.len() + next;
                            }
                        }
                        KeyCode::Enter => {
                            if form.is_button(form.focus) {
                                let bi = form.button_index(form.focus).unwrap_or(0);
                                if bi == form.buttons.len().saturating_sub(1) {
                                    submit = true;
                                } else {
                                    close_cancel = true;
                                }
                            } else if let Some(field) = form.current_field() {
                                match field.kind {
                                    FieldKind::Checkbox => field.toggle(),
                                    FieldKind::TextArea => {
                                        field.append('\n');
                                    }
                                    _ => {
                                        if form.total_items() > 0 {
                                            form.focus = (form.focus + 1) % form.total_items();
                                        }
                                    }
                                }
                            }
                        }
                        KeyCode::Char(' ') => {
                            if let Some(field) = form.current_field()
                                && field.kind == FieldKind::Checkbox
                            {
                                field.toggle();
                            } else if let Some(field) = form.current_field()
                                && !field.disabled
                            {
                                field.append(' ');
                            }
                        }
                        KeyCode::Char(ch) => {
                            if key.modifiers.contains(KeyModifiers::CONTROL)
                                && matches!(ch, 'v' | 'V')
                            {
                                accept_text = true;
                            } else if !key.modifiers.contains(KeyModifiers::CONTROL)
                                && let Some(field) = form.current_field()
                                && !field.disabled
                                && field.kind != FieldKind::Checkbox
                            {
                                field.append(ch);
                            }
                        }
                        KeyCode::Backspace => {
                            if let Some(field) = form.current_field()
                                && !field.disabled
                            {
                                field.backspace();
                            }
                        }
                        _ => {}
                    }
                    if accept_text
                        && let Some(text) = clipboard::read()
                        && let Some(field) = form.current_field()
                        && !field.disabled
                        && field.kind != FieldKind::Checkbox
                    {
                        field.value.push_str(&text);
                    }
                }
                if let Some(Overlay::Form(form)) = self.overlay.as_mut() {
                    // What will be encrypted is a secret, and so is what has been encrypted.
                    match form.kind {
                        FormKind::AddSecret => form.fields[1].secret = form.fields[2].as_bool(),
                        FormKind::EditSecret => form.fields[1].secret |= form.fields[2].as_bool(),
                        _ => {}
                    }
                }
                if close_cancel {
                    self.overlay = None;
                } else if submit {
                    self.submit_form();
                }
            }
        }
    }

    fn handle_main_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        let recent_count = self.recent.len().min(3);
        let count = 5 + recent_count;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.main_selected = self.main_selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.main_selected + 1 < count {
                    self.main_selected += 1;
                }
            }
            KeyCode::Home => self.main_selected = 0,
            KeyCode::End => self.main_selected = count.saturating_sub(1),
            KeyCode::Enter => {
                if self.main_selected >= 5 {
                    if let Some(path) = self.recent.get(self.main_selected - 5).cloned() {
                        self.open_vault(PathBuf::from(path));
                    }
                    return;
                }
                let page = match self.main_selected {
                    0 => Page::Vaults,
                    1 => Page::Profiles,
                    2 => Page::Environments,
                    3 => Page::System,
                    _ => Page::Help,
                };
                self.navigate(page);
            }
            KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => self.should_quit = true,
            KeyCode::Char('v') | KeyCode::Char('V') => self.navigate(Page::Vaults),
            KeyCode::Char('p') | KeyCode::Char('P') => self.navigate(Page::Profiles),
            KeyCode::Char('e') | KeyCode::Char('E') => self.navigate(Page::Environments),
            KeyCode::Char('s') | KeyCode::Char('S') => self.navigate(Page::System),
            KeyCode::Char('h') | KeyCode::Char('H') => self.navigate(Page::Help),
            _ => {}
        }
    }

    fn handle_vaults_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        if key.code == KeyCode::Tab || key.code == KeyCode::BackTab {
            self.vault_focus = if self.vault_focus == 0 { 1 } else { 0 };
            return;
        }
        if key.code == KeyCode::Char('q') || key.code == KeyCode::Char('Q') {
            self.go_back();
            return;
        }
        match key.code {
            KeyCode::Esc => self.go_back(),
            KeyCode::Char('/') if self.vault_focus == 1 => {
                let current = self.vault_filter.clone();
                let form = FormModal::new(
                    FormKind::FilterVaults,
                    "Filter Vault Files",
                    vec![FormField::text("Filter", &current)],
                )
                .buttons(&["Cancel", "Apply"]);
                self.show_form(form);
            }
            KeyCode::Char('m') | KeyCode::Char('M') => self.vaults_actions_menu(),
            KeyCode::Char('a') | KeyCode::Char('A') => {
                let dir = self.displayed_directory();
                self.cwd = dir;
                self.navigate(Page::VaultNew);
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_vault_browser();
            }
            _ => {}
        }
        if self.vault_focus == 0 {
            let len = self.vault_dirs.len();
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    if self.vault_dir_selected > 0 {
                        self.vault_dir_selected -= 1;
                        self.vault_file_selected = 0;
                        self.update_vault_files_for_displayed_dir();
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.vault_dir_selected + 1 < len {
                        self.vault_dir_selected += 1;
                        self.vault_file_selected = 0;
                        self.update_vault_files_for_displayed_dir();
                    }
                }
                KeyCode::Home => {
                    self.vault_dir_selected = 0;
                    self.update_vault_files_for_displayed_dir();
                }
                KeyCode::End if len > 0 => {
                    self.vault_dir_selected = len - 1;
                    self.update_vault_files_for_displayed_dir();
                }
                KeyCode::Enter | KeyCode::Right => {
                    if let Some(entry) = self.vault_dirs.get(self.vault_dir_selected).cloned() {
                        if entry.path != self.cwd || self.vault_dir_selected > 0 {
                            self.cwd = entry.path;
                            self.vault_dir_selected = 0;
                            self.vault_file_selected = 0;
                            self.vault_filter.clear();
                            self.refresh_vault_browser();
                        } else {
                            self.update_vault_files_for_displayed_dir();
                        }
                    }
                }
                KeyCode::Backspace | KeyCode::Left => self.go_parent_dir(),
                _ => {}
            }
        } else {
            let len = self.vault_files.len();
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.vault_file_selected = self.vault_file_selected.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.vault_file_selected + 1 < len {
                        self.vault_file_selected += 1;
                    }
                }
                KeyCode::Home => self.vault_file_selected = 0,
                KeyCode::End if len > 0 => self.vault_file_selected = len - 1,
                KeyCode::Enter | KeyCode::Right => {
                    if let Some(file) = self.selected_vault_file() {
                        self.open_vault(file.path);
                    } else {
                        self.show_error("No vault files available to open");
                    }
                }
                KeyCode::Backspace | KeyCode::Left => self.go_parent_dir(),
                KeyCode::Char('e') | KeyCode::Char('E') => self.edit_selected_vault(),
                KeyCode::Char('d') | KeyCode::Char('D') => self.delete_selected_vault(),
                _ => {}
            }
        }
    }

    fn go_parent_dir(&mut self) {
        if let Some(parent) = self.cwd.parent()
            && parent != self.cwd
        {
            let old_name = self
                .cwd
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.cwd = parent.to_path_buf();
            self.vault_dir_selected = 0;
            self.vault_file_selected = 0;
            self.refresh_vault_browser();
            if let Some(idx) = self
                .vault_dirs
                .iter()
                .position(|e| e.name == old_name && e.path != self.cwd)
            {
                self.vault_dir_selected = idx;
                self.update_vault_files_for_displayed_dir();
            }
        }
    }

    fn edit_selected_vault(&mut self) {
        let Some(file) = self.selected_vault_file() else {
            self.show_error("No vault files available to edit");
            return;
        };
        match Vault::open(file.path.to_str().unwrap_or("")) {
            Ok(vault) => {
                let unlocked = self.could_access_vault(&vault);
                let granted = self.profile_envs_for_accessors(&vault);
                let self_env = if self.isolated {
                    None
                } else {
                    Environment::get_self()
                };
                let share_self = self_env
                    .as_ref()
                    .map(|se| granted.iter().any(|g| g.public_key == se.public_key))
                    .unwrap_or(false);
                self.vault_form = Some(VaultFormState {
                    editing: true,
                    path: file.path.to_string_lossy().into_owned(),
                    dir: file
                        .path
                        .parent()
                        .map(Path::to_path_buf)
                        .unwrap_or_else(|| self.cwd.clone()),
                    name: vault.name(),
                    file_name: file.name.clone(),
                    namespace: vault.namespace(),
                    config_field: 0,
                    option_field: 0,
                    hash: vault.spec.config.hash,
                    pq: true,
                    access_query: String::new(),
                    search_results: Vec::new(),
                    granted,
                    share_with_self: share_self,
                    share_with_k8s: false,
                    k8s_env: None,
                    has_offered_root: false,
                    focus: 0,
                    search_selected: 0,
                    granted_selected: 0,
                    unlocked,
                });
                self.page = Page::VaultEdit;
                self.vault_form_interacted = false;
                self.vault_form_help_active = false;
                self.vault_form_help_focus = 0;
                self.overlay = None;
                self.message.clear();
                self.is_error = false;
                self.history.push(Page::Vaults);
            }
            Err(error) => self.show_error(format!("Error loading vault: {error}")),
        }
    }

    fn could_access_vault(&self, vault: &Vault) -> bool {
        if self.isolated {
            return false;
        }
        if let Ok(key) = session::get_secret_key()
            && vault.is_accessible_by(&key)
        {
            return true;
        }
        if let Some(self_env) = Environment::get_self()
            && let Ok(accessors) = vault.list_accessors()
            && accessors
                .iter()
                .any(|pk| pk.to_slv_string().ok().as_deref() == Some(self_env.public_key.as_str()))
        {
            return true;
        }
        false
    }

    fn profile_envs_for_accessors(&self, vault: &Vault) -> Vec<Environment> {
        let mut out = Vec::new();
        let profile = if self.isolated {
            None
        } else {
            profiles::get_active_profile().ok()
        };
        let root = profile.as_ref().and_then(|p| p.get_root().ok().flatten());
        let mut accessors = vault.list_accessors().unwrap_or_default();
        accessors.sort_by(|a, b| {
            a.to_slv_string()
                .unwrap_or_default()
                .cmp(&b.to_slv_string().unwrap_or_default())
        });
        for key in accessors {
            let key_str = key.to_slv_string().unwrap_or_default();
            let env = match &profile {
                Some(profile) => match profile.get_env(&key_str) {
                    Ok(Some(found)) => Some(found),
                    _ => root.clone().filter(|root| root.public_key == key_str),
                },
                None => None,
            };
            out.push(env.unwrap_or_else(|| Environment {
                public_key: key_str.clone(),
                name: "Unknown".to_string(),
                email: "Unknown".to_string(),
                env_type: SERVICE.to_string(),
                tags: Vec::new(),
                binding: String::new(),
            }));
        }
        out
    }

    fn delete_selected_vault(&mut self) {
        let Some(file) = self.selected_vault_file() else {
            self.show_error("No vault files available to delete");
            return;
        };
        let name = file.name.clone();
        let path = file.path.clone();
        self.show_confirm(
            "Confirm Destructive Action",
            format!(
                "Are you sure you want to delete vault '{name}'?\n\nThis action cannot be undone."
            ),
            "Delete",
            "Cancel",
            true,
            move |app| match fs::remove_file(&path) {
                Ok(()) => {
                    app.refresh_vault_browser();
                    app.show_info(format!("Vault '{name}' deleted successfully"));
                }
                Err(error) => app.show_error(format!("Error deleting vault: {error}")),
            },
        );
    }

    fn vaults_actions_menu(&mut self) {
        let mut items = Vec::new();
        items.push(ActionItem {
            label: "New vault".to_string(),
            description: "Create a vault in the currently displayed directory".to_string(),
            danger: false,
            action: Box::new(|app| {
                let dir = app.displayed_directory();
                app.cwd = dir;
                app.navigate(Page::VaultNew);
            }),
        });
        items.push(ActionItem {
            label: "Filter vault files...".to_string(),
            description: "Filter vault files in the current directory by name".to_string(),
            danger: false,
            action: Box::new(|app| {
                let current = app.vault_filter.clone();
                let form = FormModal::new(
                    FormKind::FilterVaults,
                    "Filter Vault Files",
                    vec![FormField::text("Filter", &current)],
                )
                .buttons(&["Cancel", "Apply"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: "Search vaults recursively...".to_string(),
            description: "Find vault files in subdirectories".to_string(),
            danger: false,
            action: Box::new(|app| {
                let dir = app.displayed_directory().display().to_string();
                let form = FormModal::new(
                    FormKind::RecursiveSearch,
                    "Search Vaults Recursively",
                    vec![
                        FormField::text("Directory", &dir),
                        FormField::text("Filter", ""),
                    ],
                )
                .buttons(&["Cancel", "Search"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: "Show vault details summary".to_string(),
            description: "List vaults with name, namespace, secret and accessor counts".to_string(),
            danger: false,
            action: Box::new(|app| app.show_vault_details_summary()),
        });
        items.push(ActionItem {
            label: "Edit selected vault".to_string(),
            description: "Open the selected vault for editing".to_string(),
            danger: false,
            action: Box::new(|app| app.edit_selected_vault()),
        });
        items.push(ActionItem {
            label: "Rename selected vault".to_string(),
            description: "Rename the selected vault file".to_string(),
            danger: false,
            action: Box::new(|app| {
                if let Some(file) = app.selected_vault_file() {
                    let form = FormModal::new(
                        FormKind::RenameVault,
                        "Rename Vault",
                        vec![FormField::text("New File Name", &file.name)],
                    )
                    .buttons(&["Cancel", "Rename"]);
                    app.show_form(form);
                } else {
                    app.show_error("No vault files available to rename");
                }
            }),
        });
        items.push(ActionItem {
            label: "Refresh".to_string(),
            description: "Rescan the current directory".to_string(),
            danger: false,
            action: Box::new(|app| app.refresh_vault_browser()),
        });
        items.push(ActionItem {
            label: "Delete selected vault".to_string(),
            description: "Delete the selected vault file".to_string(),
            danger: true,
            action: Box::new(|app| app.delete_selected_vault()),
        });
        self.show_action_menu("Vaults — Actions", items);
    }

    fn show_vault_details_summary(&mut self) {
        let dir = self.displayed_directory();
        let files = self.vault_files.clone();
        if files.is_empty() {
            self.show_info("No vaults found in the current directory.");
            return;
        }
        let mut out = format!("Vaults in {} ({})\n\n", dir.display(), files.len());
        for file in files {
            let full = file.path.to_string_lossy().to_string();
            match Vault::open(&full) {
                Ok(vault) => {
                    let accessors = vault.list_accessors().map(|a| a.len()).unwrap_or(0);
                    let namespace = if vault.namespace().is_empty() {
                        "-".to_string()
                    } else {
                        vault.namespace()
                    };
                    let name = if vault.name().is_empty() {
                        "-".to_string()
                    } else {
                        vault.name()
                    };
                    let accessible = if file.accessible { "yes" } else { "no" };
                    out.push_str(&format!(
                        "{}\n  Name: {} | Namespace: {} | Secrets: {} | Accessors: {} | Accessible: {}\n\n",
                        file.name,
                        name,
                        namespace,
                        vault.get_item_names().len(),
                        accessors,
                        accessible
                    ));
                }
                Err(error) => {
                    out.push_str(&format!("{}\n  error: {}\n\n", file.name, error));
                }
            }
        }
        self.show_text("Vault Details Summary", out, true);
    }

    fn handle_vault_view_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        if key.code == KeyCode::Tab {
            self.vault_view_focus = (self.vault_view_focus + 1) % 3;
            if self.vault_view_focus == 2 {
                self.vault_items_have_selection = true;
            }
            return;
        }
        if key.code == KeyCode::BackTab {
            self.vault_view_focus = (self.vault_view_focus + 2) % 3;
            if self.vault_view_focus == 2 {
                self.vault_items_have_selection = true;
            }
            return;
        }
        if matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q')) {
            self.go_back();
            return;
        }
        if key.code == KeyCode::Esc {
            self.go_back();
            return;
        }
        if matches!(key.code, KeyCode::Char('l') | KeyCode::Char('L')) {
            self.toggle_vault_lock();
            return;
        }
        if matches!(key.code, KeyCode::Char('x') | KeyCode::Char('X')) {
            self.reveal_selected_secret();
            return;
        }
        if matches!(key.code, KeyCode::Char('r') | KeyCode::Char('R')) {
            if let Some(path) = self.vault.as_ref().map(|v| v.0.clone()) {
                self.refresh_current_vault(&path);
            }
            return;
        }
        if matches!(key.code, KeyCode::Char('h') | KeyCode::Char('H')) {
            self.open_history();
            return;
        }
        if matches!(key.code, KeyCode::Char('m') | KeyCode::Char('M')) {
            self.vault_actions_menu();
            return;
        }
        if matches!(key.code, KeyCode::Char('e') | KeyCode::Char('E')) {
            if self.vault_view_focus == 2 {
                self.edit_selected_secret_modal();
            } else {
                self.open_vault_edit_page();
            }
            return;
        }
        if key.code == KeyCode::Char('/') {
            let current = self.vault_item_filter.clone();
            let form = FormModal::new(
                FormKind::FilterVaultItems,
                "Filter Secrets",
                vec![FormField::text("Filter", &current)],
            )
            .buttons(&["Cancel", "Apply"]);
            self.show_form(form);
            return;
        }
        match self.vault_view_focus {
            0 => {
                let count = 6usize;
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        if self.vault_detail_selected > 1 {
                            self.vault_detail_selected -= 1;
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if self.vault_detail_selected + 1 < count {
                            self.vault_detail_selected += 1;
                        }
                    }
                    KeyCode::Home => self.vault_detail_selected = 1,
                    KeyCode::End => self.vault_detail_selected = count - 1,
                    KeyCode::Char('c') | KeyCode::Char('C') => {
                        if let Some((path, vault, _)) = &self.vault {
                            let value = match self.vault_detail_selected {
                                1 => path.clone(),
                                2 => vault.name(),
                                3 => vault.namespace(),
                                4 => "Status".to_string(),
                                5 => vault.spec.config.public_key.clone(),
                                _ => vault
                                    .list_accessors()
                                    .map(|a| a.len().to_string())
                                    .unwrap_or_default(),
                            };
                            clipboard::write(&value);
                            self.set_message("Copied metadata value");
                        }
                    }
                    _ => {}
                }
            }
            1 => {
                let accessors = self.vault_accessors();
                let count = accessors.len();
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        if self.vault_accessor_selected > 0 {
                            self.vault_accessor_selected -= 1;
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if self.vault_accessor_selected + 1 < count {
                            self.vault_accessor_selected += 1;
                        }
                    }
                    KeyCode::Home => self.vault_accessor_selected = 0,
                    KeyCode::End if count > 0 => self.vault_accessor_selected = count - 1,
                    KeyCode::Enter => {
                        if let Some(entry) = accessors.get(self.vault_accessor_selected).cloned() {
                            let mut lines = vec![format!("Type: {}", entry.kind)];
                            if !entry.name.is_empty() {
                                lines.push(format!("Name: {}", entry.name));
                            }
                            if !entry.email.is_empty() {
                                lines.push(format!("Email: {}", entry.email));
                            }
                            lines.push("Public Key:".to_string());
                            self.show_details("Accessor Details", lines, entry.key, false);
                        }
                    }
                    KeyCode::Char('c') | KeyCode::Char('C') => {
                        if let Some(entry) = accessors.get(self.vault_accessor_selected) {
                            clipboard::write(&entry.key);
                            self.set_message("Copied accessor public key");
                        }
                    }
                    _ => {}
                }
            }
            _ => {
                let items = self.visible_vault_items();
                let count = items.len();
                // selection index is table row; rows start at 1
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        if self.vault_item_selected > 1 {
                            self.vault_item_selected -= 1;
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if self.vault_item_selected < count {
                            self.vault_item_selected += 1;
                        }
                    }
                    KeyCode::Home => self.vault_item_selected = 1.min(count),
                    KeyCode::End if count > 0 => self.vault_item_selected = count,
                    KeyCode::Enter => self.show_selected_item_details(),
                    KeyCode::Char('a') | KeyCode::Char('A') => self.add_secret_modal(),
                    KeyCode::Char('d') | KeyCode::Char('D') => self.delete_selected_secret(),
                    KeyCode::Char('c') | KeyCode::Char('C') => self.copy_selected_secret(),
                    _ => {}
                }
            }
        }
    }

    pub fn vault_accessors(&self) -> Vec<AccessorEntry> {
        self.cached_vault_accessors.clone()
    }

    fn compute_vault_accessors(&self) -> Vec<AccessorEntry> {
        let Some((_, vault, _)) = &self.vault else {
            return Vec::new();
        };
        let accessors = vault.list_accessors().unwrap_or_default();
        if self.isolated {
            return accessors
                .into_iter()
                .map(|key| AccessorEntry {
                    key: key.to_slv_string().unwrap_or_default(),
                    kind: "Unknown".to_string(),
                    name: String::new(),
                    email: String::new(),
                })
                .collect();
        }
        let profile = profiles::get_active_profile().ok();
        let root = profile.as_ref().and_then(|p| p.get_root().ok().flatten());
        let self_env = self.cached_self_environment.clone();
        let mut out = Vec::new();
        for accessor in accessors {
            let Ok(key) = accessor.to_slv_string() else {
                continue;
            };
            let mut entry = AccessorEntry {
                key: key.clone(),
                kind: "Unknown".to_string(),
                name: String::new(),
                email: String::new(),
            };
            if let Some(se) = &self_env
                && se.public_key == key
            {
                entry.kind = "Self".to_string();
                entry.name = se.name.clone();
                entry.email = se.email.clone();
            } else if let Some(root) = &root
                && root.public_key == key
            {
                entry.kind = "Root".to_string();
                entry.name = root.name.clone();
                entry.email = root.email.clone();
            } else if let Some(profile) = &profile
                && let Ok(Some(env)) = profile.get_env(&key)
            {
                entry.kind = if env.env_type == USER {
                    "User"
                } else {
                    "Service"
                }
                .to_string();
                entry.name = env.name;
                entry.email = env.email;
            }
            out.push(entry);
        }
        out
    }

    pub fn visible_vault_items(&self) -> Vec<VaultItemView> {
        let Some((_, vault, items)) = &self.vault else {
            return Vec::new();
        };
        let needle = self.vault_item_filter.to_lowercase();
        let locked = vault.is_locked();
        // Behind a dialog, everything stays concealed.
        let revealed = (self.is_revealed() && self.overlay.is_none() && self.vault_view_focus == 2)
            .then(|| self.vault_item_selected.saturating_sub(1));
        items
            .iter()
            .filter(|(name, _)| needle.is_empty() || name.to_lowercase().contains(&needle))
            .enumerate()
            .map(|(index, (name, item))| {
                let plaintext = item.is_plaintext();
                let kind = if plaintext { "Plaintext" } else { "Secret" }.to_string();
                let (value, error) = if locked && !plaintext {
                    (String::new(), false)
                } else {
                    match item.value_string() {
                        Ok(value) => (value, false),
                        Err(_) => ("Error loading item".to_string(), true),
                    }
                };
                VaultItemView {
                    name: name.clone(),
                    plaintext,
                    kind,
                    value,
                    concealed: !plaintext && !error && (locked || revealed != Some(index)),
                    error,
                    encrypted_at: item.encrypted_at().map(|t| {
                        t.with_timezone(&chrono::Local)
                            .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
                    }),
                    hash: item.hash(),
                }
            })
            .collect()
    }

    fn reveal_selected_secret(&mut self) {
        let items = self.visible_vault_items();
        let selected = items.get(self.vault_item_selected.saturating_sub(1));
        let Some(item) = selected.filter(|_| self.vault_view_focus == 2) else {
            self.set_message("Select a secret first: Tab, then ↑/↓");
            return;
        };
        if item.plaintext || item.error {
            return;
        }
        if self.vault.as_ref().is_some_and(|(_, v, _)| v.is_locked()) {
            self.show_error(
                "Cannot show a secret while the vault is locked. Press l to unlock it first.",
            );
            return;
        }
        self.toggle_reveal();
    }

    fn show_selected_item_details(&mut self) {
        let items = self.visible_vault_items();
        let idx = self.vault_item_selected.saturating_sub(1);
        let Some(item) = items.get(idx).cloned() else {
            return;
        };
        let locked = self.vault.as_ref().is_some_and(|(_, v, _)| v.is_locked());
        if locked && !item.plaintext {
            self.show_error("Cannot view secret value while vault is locked");
            return;
        }
        let mut lines = vec![
            format!("Name: {}", item.name),
            format!("Type: {}", item.kind),
        ];
        if let Some(t) = &item.encrypted_at {
            lines.push(format!("Encrypted At: {t}"));
        }
        if !item.hash.is_empty() {
            lines.push(format!("Hash: {}", item.hash));
        }
        if let Some(change) = self.past.last_change(&item.name) {
            lines.push(format!("Changed By: {change}"));
        }
        lines.push("Value:".to_string());
        let secret = !item.plaintext && !item.error;
        self.show_details("Item Details", lines, item.value, secret);
    }

    fn add_secret_modal(&mut self) {
        let mut form = FormModal::new(
            FormKind::AddSecret,
            "Add New Item",
            vec![
                FormField::text("Name *", ""),
                FormField::textarea("Value: ", "").secret(),
                FormField::checkbox("Encrypted", true).check_mark("✓"),
            ],
        )
        .buttons(&["Cancel", "Add"]);
        form.focus = 1;
        self.show_form(form);
    }

    fn edit_selected_secret_modal(&mut self) {
        let items = self.visible_vault_items();
        let idx = self.vault_item_selected.saturating_sub(1);
        let Some(item) = items.get(idx).cloned() else {
            return;
        };
        if !item.plaintext && self.vault.as_ref().is_some_and(|(_, v, _)| v.is_locked()) {
            self.show_error(
                "Cannot edit a secret while the vault is locked. Press l to unlock it first.",
            );
            return;
        }
        let value = if item.plaintext {
            FormField::textarea("Value: ", &item.value)
        } else {
            FormField::textarea("Value: ", "")
                .placeholder("Type a new value. Ctrl+X brings up the current one.")
                .secret()
        };
        let mut form = FormModal::new(
            FormKind::EditSecret,
            "Edit Item",
            vec![
                FormField::text("Name", &item.name).disabled(),
                value,
                FormField::checkbox("Encrypted", !item.plaintext).check_mark("✓"),
            ],
        )
        .buttons(&["Cancel", "Edit"]);
        form.focus = 1;
        self.show_form(form);
    }

    /// Whoever asks to see the value while editing gets the current one, ready to be changed.
    fn load_current_value(&mut self) {
        let revealed = self.is_revealed();
        let items = self.visible_vault_items();
        if let Some(Overlay::Form(form)) = self.overlay.as_mut()
            && form.kind == FormKind::EditSecret
            && revealed
            && form.fields[1].value.is_empty()
            && let Some(item) = items.into_iter().find(|i| i.name == form.fields[0].value)
            && !item.error
        {
            form.fields[1].value = item.value;
        }
    }

    fn delete_selected_secret(&mut self) {
        if !self.vault_items_have_selection {
            self.show_error("No secret selected");
            return;
        }
        let items = self.visible_vault_items();
        let idx = self.vault_item_selected.saturating_sub(1);
        let Some(item) = items.get(idx).cloned() else {
            self.show_error("No secret selected");
            return;
        };
        let name = item.name.clone();
        self.show_confirm(
            "Confirm Destructive Action",
            format!("Are you sure you want to delete the item '{name}'?\n\nThis action cannot be undone."),
            "Delete",
            "Cancel",
            true,
            move |app| {
                let Some((path, vault, _)) = app.vault.as_mut() else {
                    return;
                };
                let path = path.clone();
                match vault.delete_item(&name) {
                    Ok(()) => {
                        app.refresh_current_vault(&path);
                    }
                    Err(error) => app.show_error(format!("Error deleting item: {error}")),
                }
            },
        );
    }

    fn copy_selected_secret(&mut self) {
        let items = self.visible_vault_items();
        let idx = self.vault_item_selected.saturating_sub(1);
        let Some(item) = items.get(idx).cloned() else {
            return;
        };
        let locked = self.vault.as_ref().is_some_and(|(_, v, _)| v.is_locked());
        if locked && !item.plaintext {
            self.show_error("Cannot copy secret value while vault is locked");
            return;
        }
        if item.error {
            self.show_error("Error getting value");
            return;
        }
        clipboard::write(&item.value);
        self.set_message(format!("Copied value of '{}' to clipboard", item.name));
    }

    fn toggle_vault_lock(&mut self) {
        let Some((path, _, _)) = &self.vault else {
            self.show_error("Vault not loaded. Please reopen the vault.");
            return;
        };
        let path = path.clone();
        let is_locked = self
            .vault
            .as_ref()
            .is_some_and(|(_, vault, _)| vault.is_locked());
        if is_locked {
            let secret_key = match self.secret_key() {
                Ok(key) => key,
                Err(error) => {
                    self.show_error(format!("Error getting secret key: {error}"));
                    return;
                }
            };
            let Some((_, vault, _)) = self.vault.as_mut() else {
                return;
            };
            if let Err(error) = vault.unlock(&secret_key) {
                self.show_error(format!("Error unlocking vault: {error}"));
                return;
            }
            self.vault_kept_locked = false;
        } else {
            self.vault_kept_locked = true;
            if let Some((_, vault, _)) = self.vault.as_mut() {
                vault.lock();
            }
        }
        // Reading the file again also forgets the values that were decrypted before.
        self.refresh_current_vault(&path);
    }

    fn open_vault_edit_page(&mut self) {
        let Some((path, vault, _)) = &self.vault else {
            return;
        };
        let unlocked = self.could_access_vault(vault);
        let granted = self.profile_envs_for_accessors(vault);
        let self_env = if self.isolated {
            None
        } else {
            Environment::get_self()
        };
        let share_self = self_env
            .as_ref()
            .map(|se| granted.iter().any(|g| g.public_key == se.public_key))
            .unwrap_or(false);
        let path_buf = PathBuf::from(path);
        self.vault_form = Some(VaultFormState {
            editing: true,
            path: path.clone(),
            dir: path_buf
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.cwd.clone()),
            name: vault.name(),
            file_name: path_buf
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            namespace: vault.namespace(),
            config_field: 0,
            option_field: 0,
            hash: vault.spec.config.hash,
            pq: true,
            access_query: String::new(),
            search_results: Vec::new(),
            granted,
            share_with_self: share_self,
            share_with_k8s: false,
            k8s_env: None,
            has_offered_root: false,
            focus: 0,
            search_selected: 0,
            granted_selected: 0,
            unlocked,
        });
        self.history.push(Page::VaultView);
        self.page = Page::VaultEdit;
        self.vault_form_interacted = false;
        self.vault_form_help_active = false;
        self.vault_form_help_focus = 0;
        self.overlay = None;
    }

    fn vault_actions_menu(&mut self) {
        let locked = self.vault.as_ref().is_some_and(|(_, v, _)| v.is_locked());
        let mut items = Vec::new();
        items.push(ActionItem {
            label: "Add secret...".to_string(),
            description: "Add a new secret to this vault".to_string(),
            danger: false,
            action: Box::new(|app| app.add_secret_modal()),
        });
        items.push(ActionItem {
            label: "Import secrets from file".to_string(),
            description: "Import YAML / JSON / .env secrets into this vault".to_string(),
            danger: false,
            action: Box::new(|app| {
                let form = FormModal::new(
                    FormKind::ImportSecrets,
                    "Import Secrets",
                    vec![
                        FormField::text("File *", "").width(60),
                        FormField::checkbox("Overwrite existing secrets", false),
                    ],
                )
                .buttons(&["Cancel", "Import"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: "Export vault".to_string(),
            description: "Export secrets as JSON / YAML / env".to_string(),
            danger: false,
            action: Box::new(|app| {
                let form = FormModal::new(
                    FormKind::ExportVault,
                    "Export Vault",
                    vec![
                        FormField::text("Format", "json"),
                        FormField::checkbox("Base64 encode values", false),
                        FormField::checkbox("Include metadata", false),
                    ],
                )
                .buttons(&["Cancel", "Export"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: "Export selected secret".to_string(),
            description: "Export the selected item as JSON / YAML / env".to_string(),
            danger: false,
            action: Box::new(|app| {
                if !app.vault_items_have_selection {
                    app.show_error("Select a secret in the Items table first");
                    return;
                }
                let items = app.visible_vault_items();
                let idx = app.vault_item_selected.saturating_sub(1);
                let Some(item) = items.get(idx).cloned() else {
                    app.show_error("Select a secret in the Items table first");
                    return;
                };
                let name = item.name.clone();
                let form = FormModal::new(
                    FormKind::ExportItem,
                    &format!("Export Secret: {name}"),
                    vec![
                        FormField::text("Format", "json"),
                        FormField::checkbox("Base64 encode value", false),
                        FormField::checkbox("Include metadata", false),
                    ],
                )
                .buttons(&["Cancel", "Export"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: "Show history".to_string(),
            description: "See who has changed what and when, and bring back old values".to_string(),
            danger: false,
            action: Box::new(|app| app.open_history()),
        });
        items.push(ActionItem {
            label: "Edit vault metadata & access".to_string(),
            description: "Open the vault edit page for metadata and access".to_string(),
            danger: false,
            action: Box::new(|app| app.open_vault_edit_page()),
        });
        items.push(ActionItem {
            label: "Update vault metadata".to_string(),
            description: "Edit name, namespace and K8s secret type".to_string(),
            danger: false,
            action: Box::new(|app| {
                if let Some((_, vault, _)) = &app.vault {
                    let form = FormModal::new(
                        FormKind::EditVaultMetadata,
                        "Update Vault Metadata",
                        vec![
                            FormField::text("Vault Name", &vault.name()).width(50),
                            FormField::text("K8s Namespace", &vault.namespace()).width(50),
                            FormField::text("K8s Secret Type", &vault.vault_type).width(50),
                        ],
                    )
                    .buttons(&["Cancel", "Save"]);
                    app.show_form(form);
                }
            }),
        });
        items.push(ActionItem {
            label: "Transform from K8s Secret file".to_string(),
            description: "Convert a Kubernetes Secret file into this vault".to_string(),
            danger: false,
            action: Box::new(|app| {
                let form = FormModal::new(
                    FormKind::TransformK8s,
                    "From K8s Secret",
                    vec![FormField::text("Secret File *", "").width(60)],
                )
                .buttons(&["Cancel", "Transform"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: "Reference file into vault (ref)".to_string(),
            description: "Move file values into the vault and replace them with references"
                .to_string(),
            danger: false,
            action: Box::new(|app| {
                let form = FormModal::new(
                    FormKind::RefFile,
                    "Reference File into Vault",
                    vec![
                        FormField::text("File *", "").width(60),
                        FormField::text("Secret Prefix", "").width(40),
                        FormField::checkbox("Overwrite existing secrets", false),
                        FormField::checkbox("Preview only (dry run)", false),
                    ],
                )
                .buttons(&["Cancel", "Reference"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: "Dereference file from vault (deref)".to_string(),
            description: "Replace SLV references in a file with actual secret values".to_string(),
            danger: false,
            action: Box::new(|app| {
                let form = FormModal::new(
                    FormKind::DerefFile,
                    "Dereference File",
                    vec![
                        FormField::text("File *", "").width(60),
                        FormField::checkbox("Preview only (do not write file)", false),
                    ],
                )
                .buttons(&["Cancel", "Dereference"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: "Run command with secrets (run)".to_string(),
            description: "Run a command or shell with vault secrets as env vars".to_string(),
            danger: false,
            action: Box::new(|app| {
                let form = FormModal::new(
                    FormKind::RunVault,
                    "Run with Vault Secrets",
                    vec![
                        FormField::text("Command", "")
                            .width(60)
                            .placeholder("Leave empty for an interactive shell"),
                        FormField::text("Env Prefix", "").width(30),
                    ],
                )
                .buttons(&["Cancel", "Run"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: "Grant access via Kubernetes...".to_string(),
            description: "Share vault with the Kubernetes environment key (PQ or ECC)".to_string(),
            danger: false,
            action: Box::new(|app| {
                let form = FormModal::new(
                    FormKind::GrantK8sAccess,
                    "Grant Access via Kubernetes",
                    vec![FormField::checkbox("Prefer quantum-safe key", true)],
                )
                .buttons(&["Cancel", "Grant"]);
                app.show_form(form);
            }),
        });
        items.push(ActionItem {
            label: if locked {
                "Unlock vault".to_string()
            } else {
                "Lock vault".to_string()
            },
            description: if locked {
                "Open the secrets with your key".to_string()
            } else {
                "Keep the secrets closed until you unlock them".to_string()
            },
            danger: false,
            action: Box::new(|app| app.toggle_vault_lock()),
        });
        items.push(ActionItem {
            label: "Reload vault".to_string(),
            description: "Reload vault contents from disk".to_string(),
            danger: false,
            action: Box::new(|app| {
                if let Some(path) = app.vault.as_ref().map(|v| v.0.clone()) {
                    app.refresh_current_vault(&path);
                    app.set_message("Vault reloaded");
                }
            }),
        });
        items.push(ActionItem {
            label: "Delete selected secret".to_string(),
            description: "Delete the selected secret from this vault".to_string(),
            danger: true,
            action: Box::new(|app| app.delete_selected_secret()),
        });
        self.show_action_menu("Vault Actions", items);
    }

    fn handle_profiles_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.profile_selected = self.profile_selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.profile_selected + 1 < self.profile_list.len() {
                    self.profile_selected += 1;
                }
            }
            KeyCode::Home => self.profile_selected = 0,
            KeyCode::End if !self.profile_list.is_empty() => {
                self.profile_selected = self.profile_list.len() - 1
            }
            KeyCode::Enter => {
                if let Some(name) = self.profile_list.get(self.profile_selected).cloned() {
                    match profiles::set_active_profile(&name) {
                        Ok(()) => {
                            self.set_message(format!("Activated profile: {name}"));
                            self.reload_profiles();
                        }
                        Err(error) => self.show_error(error.to_string()),
                    }
                }
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => self.go_back(),
            KeyCode::Char('a') | KeyCode::Char('A') | KeyCode::Char('n') | KeyCode::Char('N') => {
                self.new_profile_menu()
            }
            KeyCode::Char('s') | KeyCode::Char('S') => self.sync_active_profile(),
            KeyCode::Char('d') | KeyCode::Char('D') => self.delete_selected_profile(),
            KeyCode::Char('c') | KeyCode::Char('C') => {
                if let Some(name) = self.profile_list.get(self.profile_selected) {
                    clipboard::write(name);
                    self.set_message(format!("Copied profile name: {name}"));
                }
            }
            KeyCode::Char('/') => {
                let current = self.profile_filter.clone();
                let form = FormModal::new(
                    FormKind::FilterProfiles,
                    "Filter Profiles",
                    vec![FormField::text("Filter", &current)],
                )
                .buttons(&["Cancel", "Apply"]);
                self.show_form(form);
            }
            KeyCode::Char('m') | KeyCode::Char('M') => self.profiles_actions_menu(),
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.reload_profiles();
                self.set_message("Refreshed profiles");
            }
            _ => {}
        }
    }

    fn new_profile_menu(&mut self) {
        let mut items = Vec::new();
        for remote_type in profiles::list_remote_names() {
            let label = format!("New {remote_type} profile");
            items.push(ActionItem {
                label,
                description: format!("Set up a new profile backed by a {remote_type} remote"),
                danger: false,
                action: Box::new(move |app| app.show_new_profile_form(remote_type)),
            });
        }
        self.show_action_menu("New Profile — Select Remote Type", items);
    }

    fn profiles_actions_menu(&mut self) {
        let mut items = Vec::new();
        for remote_type in profiles::list_remote_names() {
            let label = format!("New {remote_type} profile");
            items.push(ActionItem {
                label,
                description: format!("Set up a new profile backed by a {remote_type} remote"),
                danger: false,
                action: Box::new(move |app| app.show_new_profile_form(remote_type)),
            });
        }
        items.push(ActionItem {
            label: "Sync active profile".to_string(),
            description: "Pull latest changes from remote".to_string(),
            danger: false,
            action: Box::new(|app| app.sync_active_profile()),
        });
        items.push(ActionItem {
            label: "Refresh".to_string(),
            description: "Reload the profile list".to_string(),
            danger: false,
            action: Box::new(|app| {
                app.reload_profiles();
                app.set_message("Refreshed profiles");
            }),
        });
        items.push(ActionItem {
            label: "Delete selected profile".to_string(),
            description: "Remove the selected local profile".to_string(),
            danger: true,
            action: Box::new(|app| app.delete_selected_profile()),
        });
        self.show_action_menu("Profiles — Actions", items);
    }

    fn show_new_profile_form(&mut self, remote_type: &str) {
        let args = profiles::get_remote_type_args(remote_type);
        let mut fields = vec![
            FormField::text("Name *", "").width(40),
            FormField::checkbox("Read-only", false),
            FormField::text("Sync Interval", "1h").width(20),
        ];
        for arg in args {
            let label = if arg.required {
                format!("{} *", arg.name)
            } else {
                arg.name.to_string()
            };
            let field = if arg.sensitive {
                FormField::password(&label, "").width(50)
            } else {
                FormField::text(&label, "").width(50)
            };
            let _ = arg.description;
            fields.push(field);
        }
        let kind = if remote_type == "git" {
            FormKind::NewProfileGit
        } else {
            FormKind::NewProfileHttp
        };
        let title = format!("New {remote_type} Profile");
        let form = FormModal::new(kind, &title, fields).buttons(&["Cancel", "Create"]);
        self.show_form(form);
    }

    fn sync_active_profile(&mut self) {
        let Some(active) = self.active_profile_name() else {
            self.show_error("No active profile set");
            return;
        };
        match profiles::get_active_profile() {
            Ok(mut profile) => match profile.pull() {
                Ok(()) => {
                    self.set_message(format!("Profile {active} synced successfully"));
                    self.reload_profiles();
                }
                Err(error) => self.show_error(format!("Error syncing profile: {error}")),
            },
            Err(error) => self.show_error(format!("Error syncing profile: {error}")),
        }
    }

    fn delete_selected_profile(&mut self) {
        let Some(name) = self.profile_list.get(self.profile_selected).cloned() else {
            self.show_error("No profile selected");
            return;
        };
        self.show_confirm(
            "Confirm Destructive Action",
            format!("Are you sure you want to delete profile '{name}'?\n\nThis removes the local profile data. Remote data is not affected."),
            "Delete",
            "Cancel",
            true,
            move |app| match profiles::delete(&name) {
                Ok(()) => {
                    app.set_message(format!("Deleted profile: {name}"));
                    app.profile_selected = app.profile_selected.saturating_sub(1);
                    app.reload_profiles();
                }
                Err(error) => app.show_error(error.to_string()),
            },
        );
    }

    pub fn env_detail_fields(env: &Environment) -> Vec<(&'static str, String)> {
        let mut rows = vec![(
            "Name",
            if env.name.is_empty() {
                "Unnamed".to_string()
            } else {
                env.name.clone()
            },
        )];
        if !env.env_type.is_empty() {
            rows.push(("Type", env.env_type.clone()));
        }
        if !env.email.is_empty() {
            rows.push(("Email", env.email.clone()));
        }
        if !env.tags.is_empty() {
            rows.push(("Tags", env.tags.join(", ")));
        }
        if !env.public_key.is_empty() {
            rows.push(("Public Key", env.public_key.clone()));
        }
        if let Ok(eds) = envproviders::shareable_definition(env) {
            rows.push(("EDS", eds));
        }
        if !env.binding.is_empty() {
            rows.push(("Secret Binding", env.binding.clone()));
        }
        rows
    }

    fn env_top_table_key(
        &mut self,
        key: ratatui::crossterm::event::KeyEvent,
        self_table: bool,
    ) -> bool {
        use ratatui::crossterm::event::KeyCode;
        let env = if self_table {
            if self.isolated {
                None
            } else {
                Environment::get_self()
            }
        } else {
            self.session_environment()
        };
        let Some(env) = env else {
            return false;
        };
        let rows = Self::env_detail_fields(&env);
        let selected = if self_table {
            &mut self.env_self_selected
        } else {
            &mut self.env_session_selected
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                *selected = selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if *selected + 1 < rows.len() {
                    *selected += 1;
                }
            }
            KeyCode::Home => *selected = 0,
            KeyCode::End if !rows.is_empty() => *selected = rows.len() - 1,
            KeyCode::Char('x') | KeyCode::Char('X') => self.toggle_reveal(),
            KeyCode::Char('c') | KeyCode::Char('C') => {
                if let Some((label, value)) = rows.get(*selected) {
                    if value.is_empty() {
                        self.show_error("No value to copy");
                    } else {
                        clipboard::write(value);
                        self.set_message(format!("Copied {label} to clipboard"));
                    }
                }
            }
            _ => {}
        }
        true
    }

    fn handle_env_search_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        match key.code {
            KeyCode::Esc => {
                if matches!(self.env_view, EnvView::Eds(_)) {
                    self.reset_env_search_view();
                    self.env_focus = EnvFocus::Results;
                } else {
                    self.go_back();
                }
            }
            KeyCode::Backspace => {
                self.env_query.pop();
                self.update_env_search();
            }
            KeyCode::Char(ch) if !ch.is_control() => {
                self.env_query.push(ch);
                self.update_env_search();
            }
            _ => {}
        }
    }

    fn handle_envs_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        if let Some(edit) = self.env_edit.as_mut() {
            match key.code {
                KeyCode::Esc => {
                    self.env_edit = None;
                    self.env_focus = EnvFocus::Details;
                }
                KeyCode::Tab | KeyCode::Down => {
                    edit.focus = (edit.focus + 1) % 4;
                }
                KeyCode::BackTab | KeyCode::Up => {
                    edit.focus = (edit.focus + 3) % 4;
                }
                KeyCode::Enter if edit.focus > 0 => {
                    let action = edit.focus;
                    let field = edit.field.clone();
                    let value = edit.value.trim().to_string();
                    self.env_edit = None;
                    match action {
                        1 => {}
                        2 => self.apply_env_edit(&field, &value, true),
                        _ => self.apply_env_edit(&field, &value, false),
                    }
                }
                KeyCode::Enter => {
                    edit.focus = 1;
                }
                KeyCode::Char(ch) if edit.focus == 0 && !ch.is_control() => edit.value.push(ch),
                KeyCode::Backspace if edit.focus == 0 => {
                    edit.value.pop();
                }
                _ => {}
            }
            return;
        }
        // The two tables above the list have no other use for this key.
        if matches!(self.env_focus, EnvFocus::Session | EnvFocus::SelfEnv)
            && matches!(key.code, KeyCode::Char('a') | KeyCode::Char('A'))
        {
            self.navigate(Page::NewEnvironment);
            return;
        }
        let search_focus = self.env_focus == EnvFocus::Search
            && matches!(self.env_view, EnvView::List | EnvView::Eds(_));
        if !search_focus {
            if key.code == KeyCode::Tab {
                self.shift_env_focus(true);
                return;
            }
            if key.code == KeyCode::BackTab {
                self.shift_env_focus(false);
                return;
            }
            if key.code == KeyCode::Char('/') {
                self.focus_env_search();
                return;
            }
            if key.code == KeyCode::Backspace
                && matches!(self.env_view, EnvView::Details(_) | EnvView::Eds(_))
            {
                self.reset_env_search_view();
                self.env_focus = EnvFocus::Results;
                return;
            }
        }
        match &self.env_view {
            EnvView::Details(_) | EnvView::Eds(_) => {
                if self.env_focus == EnvFocus::Session {
                    self.env_top_table_key(key, false);
                    return;
                }
                if self.env_focus == EnvFocus::SelfEnv {
                    self.env_top_table_key(key, true);
                    return;
                }
                if self.env_focus == EnvFocus::Search {
                    self.handle_env_search_key(key);
                    return;
                }
                let is_eds = matches!(self.env_view, EnvView::Eds(_));
                let rows = self
                    .selected_environment()
                    .map(|env| Self::env_detail_fields(&env))
                    .unwrap_or_default();
                match key.code {
                    KeyCode::Esc => {
                        self.reset_env_search_view();
                        self.env_focus = EnvFocus::Results;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.env_details_selected = self.env_details_selected.saturating_sub(1)
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if self.env_details_selected + 1 < rows.len() {
                            self.env_details_selected += 1;
                        }
                    }
                    KeyCode::Char('x') | KeyCode::Char('X') => self.toggle_reveal(),
                    KeyCode::Char('c') | KeyCode::Char('C') => {
                        if let Some((label, text)) = rows.get(self.env_details_selected) {
                            if !text.is_empty() {
                                clipboard::write(text);
                                self.set_message(format!("Copied {label} to clipboard"));
                            } else {
                                self.set_error("No value to copy");
                            }
                        }
                    }
                    KeyCode::Char('m') | KeyCode::Char('M') => self.env_actions_menu(),
                    KeyCode::Char('e') | KeyCode::Char('E') => {
                        if !is_eds {
                            self.edit_env_fields_modal();
                        }
                    }
                    KeyCode::Char('d') | KeyCode::Char('D') => {
                        if !is_eds {
                            self.delete_selected_env();
                        }
                    }
                    KeyCode::Char('a') | KeyCode::Char('A') => {
                        if is_eds {
                            self.add_eds_to_profile(false);
                        } else {
                            self.navigate(Page::NewEnvironment);
                        }
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.env_query.clear();
                        self.env_placeholder = None;
                        self.reload_environments();
                        self.reset_env_search_view();
                        self.env_focus = EnvFocus::Results;
                    }
                    KeyCode::Enter => {
                        if !is_eds
                            && let Some((label, value)) = rows.get(self.env_details_selected)
                            && matches!(*label, "Name" | "Email" | "Tags")
                        {
                            self.env_edit = Some(EnvEditState {
                                field: (*label).to_string(),
                                value: value.clone(),
                                focus: 0,
                            });
                        }
                    }
                    _ => {}
                }
                return;
            }
            EnvView::List => {}
        }
        if self.env_focus == EnvFocus::Session {
            self.env_top_table_key(key, false);
            return;
        }
        if self.env_focus == EnvFocus::SelfEnv {
            self.env_top_table_key(key, true);
            return;
        }
        if self.env_focus == EnvFocus::Search {
            self.handle_env_search_key(key);
            return;
        }
        if key.code == KeyCode::Esc {
            self.go_back();
            return;
        }
        if key.code == KeyCode::Char('/') {
            self.focus_env_search();
            return;
        }
        match key.code {
            KeyCode::Char('a') | KeyCode::Char('A') | KeyCode::Char('n') | KeyCode::Char('N') => {
                self.navigate(Page::NewEnvironment)
            }
            KeyCode::Char('e') | KeyCode::Char('E') => self.edit_env_fields_modal(),
            KeyCode::Char('d') | KeyCode::Char('D') => self.delete_selected_env(),
            KeyCode::Char('c') | KeyCode::Char('C') => self.copy_selected_env(),
            KeyCode::Char('m') | KeyCode::Char('M') => self.env_actions_menu(),
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_environments_page();
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                if let Some(env) = self.env_list.get(self.env_selected).cloned() {
                    self.register_self_env(env);
                }
            }
            _ => {}
        }
        let len = self.env_list.len();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.env_selected = self.env_selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.env_selected + 1 < len {
                    self.env_selected += 1;
                }
            }
            KeyCode::Home => self.env_selected = 0,
            KeyCode::End if len > 0 => self.env_selected = len - 1,
            KeyCode::Enter => {
                if let Some(env) = self.selected_environment() {
                    self.env_view = EnvView::Details(env);
                    self.env_details_selected = 0;
                    self.env_focus = EnvFocus::Details;
                }
            }
            _ => {}
        }
    }

    fn apply_env_edit(&mut self, field: &str, value: &str, push: bool) {
        let Some(selected) = self.selected_environment() else {
            return;
        };
        let mut env = selected;
        match field {
            "Name" => env.name = value.to_string(),
            "Email" => env.set_email(value),
            "Tags" => {
                env.tags = value
                    .split(',')
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect();
            }
            _ => return,
        }
        if push {
            match profiles::get_active_profile() {
                Ok(mut profile) => match profile.put_env(env.clone()) {
                    Ok(()) => {
                        self.set_message(format!("Successfully pushed {field} changes to profile"));
                    }
                    Err(error) => {
                        self.show_error(format!("Error pushing changes to profile: {error}"));
                        return;
                    }
                },
                Err(error) => {
                    self.show_error(format!("Error getting active profile: {error}"));
                    return;
                }
            }
        } else {
            self.set_message(format!("Applied temporary local change to {field}"));
        }
        // Update local/env list view even for temporary edits.
        if let Some(existing) = self
            .env_list
            .iter_mut()
            .find(|e| e.public_key == env.public_key)
        {
            *existing = env.clone();
        }
        self.env_view = EnvView::Details(env.clone());
        self.env_focus = EnvFocus::Details;
        if let EnvView::Details(env) = &self.env_view {
            self.env_details_selected = self
                .env_details_selected
                .min(Self::env_detail_fields(env).len().saturating_sub(1));
        }
        if push {
            self.reload_environments();
            if let Some(updated) = self
                .env_list
                .iter()
                .find(|e| e.public_key == env.public_key)
                .cloned()
            {
                self.env_view = EnvView::Details(updated);
            }
        }
    }

    fn update_env_search(&mut self) {
        let query = self.env_query.trim().to_string();
        if query.to_ascii_uppercase().starts_with("SLV_EDS_") && query.len() > "SLV_EDS_".len() {
            match Environment::from_def_str(&query) {
                Ok(env) => {
                    self.env_list.clear();
                    self.env_view = EnvView::Eds(env);
                    self.env_placeholder = None;
                    self.env_focus = EnvFocus::Details;
                    self.env_details_selected = 0;
                }
                Err(error) => {
                    let error = error.to_string();
                    let error = if error == "empty compressed data" {
                        "panic during EDS parsing: runtime error: slice bounds out of range [1:0]"
                            .to_string()
                    } else {
                        error
                    };
                    self.env_view = EnvView::List;
                    self.env_list.clear();
                    self.env_placeholder = Some((
                        "❌ Invalid EDS".to_string(),
                        format!("Error parsing EDS: {error}"),
                    ));
                }
            }
            return;
        }
        self.env_view = EnvView::List;
        self.env_selected = 0;
        self.apply_env_filter();
    }

    fn edit_env_fields_modal(&mut self) {
        let Some(env) = self.selected_environment() else {
            self.show_error("No environment selected");
            return;
        };
        if let Err(error) = profiles::get_active_profile() {
            self.show_error(format!("No active profile: {error}"));
            return;
        }
        let tags = env.tags.join(", ");
        let label = if env.name.is_empty() {
            "Unnamed"
        } else {
            &env.name
        };
        let form = FormModal::new(
            FormKind::EditEnvironment,
            &format!("Edit Environment: {label}"),
            vec![
                FormField::text("Name", &env.name),
                FormField::text("Email", &env.email),
                FormField::text("Tags", &tags),
            ],
        )
        .buttons(&["Cancel", "Save"]);
        self.show_form(form);
    }

    fn delete_selected_env(&mut self) {
        let Some(env) = self.selected_environment() else {
            self.show_error("No environment selected");
            return;
        };
        let profile = match profiles::get_active_profile() {
            Ok(profile) => profile,
            Err(error) => {
                self.show_error(format!("No active profile: {error}"));
                return;
            }
        };
        if !profile.is_push_supported() {
            self.show_error(format!(
                "Profile ({}) does not support deleting environments",
                profile.name()
            ));
            return;
        }
        let profile_name = profile.name().to_string();
        let label = if env.name.is_empty() {
            "Unnamed".to_string()
        } else {
            env.name.clone()
        };
        self.show_confirm(
            "Confirm Destructive Action",
            format!("Are you sure you want to delete environment '{label}' from profile '{profile_name}'?"),
            "Delete",
            "Cancel",
            true,
            move |app| match profiles::get_active_profile() {
                Ok(mut profile) => match profile.delete_env(&env.public_key) {
                    Ok(_) => {
                        app.set_message(format!("Deleted environment: {label}"));
                        app.refresh_environments_page();
                    }
                    Err(error) => app.show_error(format!("Error deleting environment: {error}")),
                },
                Err(error) => app.show_error(format!("No active profile: {error}")),
            },
        );
    }

    pub fn refresh_environments_page(&mut self) {
        self.env_query.clear();
        self.env_placeholder = None;
        self.reload_environments();
        self.env_view = EnvView::List;
        self.env_edit = None;
        self.env_details_selected = 0;
        self.env_focus = EnvFocus::Results;
    }

    fn add_eds_to_profile(&mut self, as_root: bool) {
        let Some(env) = self.selected_environment() else {
            return;
        };
        let label = if env.name.is_empty() {
            "Unnamed".to_string()
        } else {
            env.name.clone()
        };
        let mut profile = match profiles::get_active_profile() {
            Ok(profile) => profile,
            Err(error) => {
                self.show_error(format!("No active profile: {error}"));
                return;
            }
        };
        if !profile.is_push_supported() {
            self.show_error(format!(
                "Profile ({}) does not support adding environments",
                profile.name()
            ));
            return;
        }
        let result = if as_root {
            profile.set_root(env)
        } else {
            profile.put_env(env)
        };
        match result {
            Ok(()) => {
                if as_root {
                    self.set_message(format!("Set {label} as root environment"));
                } else {
                    self.set_message(format!("Added environment: {label}"));
                }
                self.refresh_environments_page();
            }
            Err(error) => self.show_error(format!("Error adding environment: {error}")),
        }
    }

    fn copy_selected_env(&mut self) {
        let Some(env) = self.selected_environment() else {
            return;
        };
        let text = match self.env_focus {
            EnvFocus::Session | EnvFocus::SelfEnv => format_env_details(&env, true),
            _ => env.public_key.clone(),
        };
        clipboard::write(&text);
        self.set_message("Copied environment details to clipboard");
    }

    fn env_actions_menu(&mut self) {
        let Some(env) = self.selected_environment() else {
            self.show_info("Select an environment from the list to open actions");
            return;
        };
        let env_name = if env.name.is_empty() {
            "Unnamed".to_string()
        } else {
            env.name.clone()
        };
        let mut items = Vec::new();
        if matches!(self.env_view, EnvView::Eds(_)) {
            items.push(ActionItem {
                label: "Add to active profile".to_string(),
                description: "Import this environment into the active profile".to_string(),
                danger: false,
                action: Box::new(|app| app.add_eds_to_profile(false)),
            });
            items.push(ActionItem {
                label: "Set as root in active profile".to_string(),
                description: "Add to profile and set as root environment".to_string(),
                danger: false,
                action: Box::new(|app| app.add_eds_to_profile(true)),
            });
            let env_copy = env.clone();
            items.push(ActionItem {
                label: "Copy EDS".to_string(),
                description: "Copy environment definition string to clipboard".to_string(),
                danger: false,
                action: Box::new(move |app| {
                    if let Ok(eds) = envproviders::shareable_definition(&env_copy) {
                        clipboard::write(&eds);
                        app.set_message("Copied EDS");
                    }
                }),
            });
            self.show_action_menu(&format!("EDS Environment Actions: {env_name}"), items);
            return;
        }
        let env_copy = env.clone();
        items.push(ActionItem {
            label: "Copy EDS".to_string(),
            description: "Copy environment definition string to clipboard".to_string(),
            danger: false,
            action: Box::new({
                let env_name = env_name.clone();
                move |app| match envproviders::shareable_definition(&env_copy) {
                    Ok(eds) => {
                        clipboard::write(&eds);
                        app.set_message(format!("Copied EDS for {}", env_name));
                    }
                    Err(error) => app.show_error(error),
                }
            }),
        });
        items.push(ActionItem {
            label: "Edit environment fields".to_string(),
            description: "Edit name, email and tags".to_string(),
            danger: false,
            action: Box::new(|app| app.edit_env_fields_modal()),
        });
        let env_root = env.clone();
        items.push(ActionItem {
            label: "Set as root environment".to_string(),
            description: "Set this environment as the active profile root".to_string(),
            danger: false,
            action: Box::new({
                let env_name = env_name.clone();
                move |app| match profiles::get_active_profile() {
                    Ok(mut profile) => match profile.set_root(env_root.clone()) {
                        Ok(()) => {
                            app.set_message(format!("Set {} as root environment", env_name));
                            app.refresh_environments_page();
                        }
                        Err(error) => {
                            app.show_error(format!("Error setting root environment: {error}"))
                        }
                    },
                    Err(error) => app.show_error(format!("No active profile: {error}")),
                }
            }),
        });
        let env_self = env.clone();
        items.push(ActionItem {
            label: "Register as self environment".to_string(),
            description: "Use this user environment as self on this machine".to_string(),
            danger: false,
            action: Box::new(move |app| app.register_self_env(env_self.clone())),
        });
        items.push(ActionItem {
            label: "Show root environment".to_string(),
            description: "View the active profile root environment".to_string(),
            danger: false,
            action: Box::new(|app| {
                if let Ok(profile) = profiles::get_active_profile() {
                    match profile.get_root() {
                        Ok(Some(root)) => {
                            let label = if root.name.is_empty() {
                                "Unnamed"
                            } else {
                                &root.name
                            };
                            app.show_environment(&format!("Root Environment: {label}"), &root);
                        }
                        Ok(None) => app.show_info("No environment registered as root."),
                        Err(error) => {
                            app.show_error(format!("Error getting root environment: {error}"))
                        }
                    }
                } else {
                    app.show_error("No active profile");
                }
            }),
        });
        items.push(ActionItem {
            label: "Show self environment".to_string(),
            description: "View the environment registered on this machine".to_string(),
            danger: false,
            action: Box::new(|app| match Environment::get_self() {
                Some(env) => {
                    let label = if env.name.is_empty() {
                        "Unnamed"
                    } else {
                        &env.name
                    };
                    app.show_environment(&format!("Self Environment: {label}"), &env);
                }
                None => app.show_info("No environment registered as self."),
            }),
        });
        items.push(ActionItem {
            label: "Show Kubernetes environment".to_string(),
            description: "View cluster info and registered K8s environment key".to_string(),
            danger: false,
            action: Box::new(|app| {
                let form = FormModal::new(
                    FormKind::EnvK8sView,
                    "Show Kubernetes Environment",
                    vec![FormField::checkbox("Prefer quantum-safe key", true)],
                )
                .buttons(&["Cancel", "View"]);
                app.show_form(form);
            }),
        });
        let env_delete = env.clone();
        items.push(ActionItem {
            label: "Delete from active profile".to_string(),
            description: "Remove this environment from the active profile".to_string(),
            danger: true,
            action: Box::new(move |app| {
                let label = if env_delete.name.is_empty() { "Unnamed".to_string() } else { env_delete.name.clone() };
                let profile = match profiles::get_active_profile() {
                    Ok(profile) => profile,
                    Err(error) => {
                        app.show_error(format!("No active profile: {error}"));
                        return;
                    }
                };
                if !profile.is_push_supported() {
                    app.show_error(format!(
                        "Profile ({}) does not support deleting environments",
                        profile.name()
                    ));
                    return;
                }
                let profile_name = profile.name().to_string();
                app.show_confirm(
                    "Confirm Destructive Action",
                    format!("Are you sure you want to delete environment '{label}' from profile '{profile_name}'?"),
                    "Delete",
                    "Cancel",
                    true,
                    move |app| match profiles::get_active_profile() {
                        Ok(mut profile) => match profile.delete_env(&env_delete.public_key) {
                            Ok(_) => {
                                app.set_message(format!("Deleted environment: {label}"));
                                app.refresh_environments_page();
                            }
                            Err(error) => app.show_error(format!("Error deleting environment: {error}")),
                        },
                        Err(error) => app.show_error(format!("No active profile: {error}")),
                    },
                );
            }),
        });
        self.show_action_menu(&format!("Environment Actions: {env_name}"), items);
    }

    fn register_self_env(&mut self, env: Environment) {
        if env.env_type != USER {
            self.show_error("Only user environments can be registered as self");
            return;
        }
        if env.binding.is_empty() {
            self.pending_self_env = Some(env);
            let form = FormModal::new(
                FormKind::SelfBinding,
                "Secret Binding Required",
                vec![FormField::password("Secret Binding *", "").width(60)],
            )
            .buttons(&["Cancel", "Register"]);
            self.show_form(form);
            return;
        }
        self.finish_register_self(env);
    }

    pub fn finish_register_self(&mut self, env: Environment) {
        let label = if env.name.is_empty() {
            "Unnamed".to_string()
        } else {
            env.name.clone()
        };
        match env.set_as_self() {
            Ok(()) => {
                self.set_message(format!("Registered self environment: {label}"));
                self.reload_environments();
                let eds = env.to_def_str(true).unwrap_or_default();
                self.show_info(format!(
                    "Registered as self environment.\n\n{}\n\nEDS to share, without the secret binding:\n{eds}",
                    format_env_details(&env, false)
                ));
            }
            Err(error) => self.show_error(format!("Error registering self environment: {error}")),
        }
    }

    fn handle_new_env_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        match self.env_wizard.step {
            0 => self.handle_new_env_provider_key(key),
            1 => self.handle_new_env_metadata_key(key),
            2 => self.handle_new_env_provider_config_key(key),
            3 => self.handle_new_env_confirm_key(key),
            _ => self.handle_new_env_result_key(key),
        }
    }

    fn handle_new_env_provider_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        let providers = NewEnvWizard::providers();
        match key.code {
            KeyCode::Esc => self.go_back(),
            KeyCode::Tab | KeyCode::BackTab => {
                self.env_wizard.provider_idx =
                    (self.env_wizard.provider_idx + 1) % (providers.len() + 1);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.env_wizard.provider_idx > 0 {
                    self.env_wizard.provider_idx -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.env_wizard.provider_idx < providers.len() {
                    self.env_wizard.provider_idx += 1;
                }
            }
            KeyCode::Enter => {
                if self.env_wizard.provider_idx >= providers.len() {
                    self.go_back();
                    return;
                }
                let (id, _, _) = providers[self.env_wizard.provider_idx];
                self.env_wizard.provider = id.to_string();
                self.env_wizard.env_type = if id == "password" {
                    USER.to_string()
                } else {
                    SERVICE.to_string()
                };
                self.env_wizard.step = 1;
                self.env_wizard.metadata_focus = 0;
            }
            KeyCode::Char(ch) => {
                for (idx, (id, _, _)) in providers.iter().enumerate() {
                    if id.starts_with(ch.to_ascii_lowercase()) {
                        self.env_wizard.provider_idx = idx;
                        break;
                    }
                }
                if ch.eq_ignore_ascii_case(&'p') {
                    self.env_wizard.provider_idx = 0;
                }
                if ch.eq_ignore_ascii_case(&'d') {
                    self.env_wizard.provider_idx = 1;
                }
            }
            _ => {}
        }
    }

    fn handle_new_env_metadata_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::{KeyCode, KeyModifiers};
        let field_count = 4usize; // name, email, tags, checkbox
        let buttons = 3usize; // Next, Back, Cancel
        let total = field_count + buttons;
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
        {
            self.activate_metadata_button(0);
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.env_wizard.step = 0;
            }
            KeyCode::Tab | KeyCode::Down => {
                self.env_wizard.metadata_focus = (self.env_wizard.metadata_focus + 1) % total;
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.env_wizard.metadata_focus =
                    (self.env_wizard.metadata_focus + total - 1) % total;
            }
            KeyCode::Char(' ') if self.env_wizard.metadata_focus == 3 => {
                self.env_wizard.quantum_safe = !self.env_wizard.quantum_safe;
            }
            KeyCode::Enter => {
                if self.env_wizard.metadata_focus >= field_count {
                    self.activate_metadata_button(self.env_wizard.metadata_focus - field_count);
                } else if self.env_wizard.metadata_focus == 3 {
                    self.env_wizard.quantum_safe = !self.env_wizard.quantum_safe;
                } else {
                    self.env_wizard.metadata_focus = (self.env_wizard.metadata_focus + 1) % total;
                }
            }
            KeyCode::Char(ch) if !ch.is_control() && self.env_wizard.metadata_focus < 3 => {
                match self.env_wizard.metadata_focus {
                    0 => self.env_wizard.name.push(ch),
                    1 => self.env_wizard.email.push(ch),
                    2 => self.env_wizard.tags.push(ch),
                    _ => {}
                }
            }
            KeyCode::Backspace => match self.env_wizard.metadata_focus {
                0 => {
                    self.env_wizard.name.pop();
                }
                1 => {
                    self.env_wizard.email.pop();
                }
                2 => {
                    self.env_wizard.tags.pop();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn activate_metadata_button(&mut self, button: usize) {
        match button {
            0 => {
                if self.env_wizard.name.trim().is_empty() {
                    self.show_error("Name is required");
                    return;
                }
                if self.env_wizard.provider == "direct" {
                    self.enter_new_env_confirm();
                } else {
                    self.enter_new_env_provider_config();
                }
            }
            1 => self.env_wizard.step = 0,
            _ => self.go_back(),
        }
    }

    fn enter_new_env_provider_config(&mut self) {
        let args = envproviders::get_args(&self.env_wizard.provider);
        let mut fields = Vec::new();
        for arg in args {
            let display_name = if arg.id == "password" {
                "password"
            } else {
                arg.name
            };
            let label = if arg.required {
                format!("{} *", display_name)
            } else {
                display_name.to_string()
            };
            let mut field = if arg.id == "password" {
                FormField::password(&label, "")
            } else {
                FormField::text(&label, "").width(40)
            };
            if arg.id != "password" {
                let mut placeholder = arg.description.to_string();
                if placeholder.len() > 70 {
                    placeholder = format!("{}...", &placeholder[..67]);
                }
                field.placeholder = placeholder;
            }
            fields.push(field);
        }
        if self.env_wizard.provider == "password" {
            fields.push(
                FormField::info(
                    "Password Policy",
                    "At least 10 characters with uppercase, lowercase, digit and special character",
                )
                .width(70),
            );
            fields.push(FormField::password("Confirm Password *", "").width(40));
        }
        self.env_wizard.provider_fields = fields;
        self.env_wizard.provider_focus = 0;
        self.env_wizard.step = 2;
    }

    fn handle_new_env_provider_config_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        let field_count = self.env_wizard.provider_fields.len();
        let total = field_count + 3;
        let next_focus = |current: usize, forward: bool| -> usize {
            let mut idx = current;
            for _ in 0..total {
                idx = if forward {
                    (idx + 1) % total
                } else {
                    (idx + total - 1) % total
                };
                if idx >= field_count
                    || self.env_wizard.provider_fields[idx].kind != FieldKind::Info
                {
                    break;
                }
            }
            idx
        };
        match key.code {
            KeyCode::Esc => self.env_wizard.step = 1,
            KeyCode::Tab | KeyCode::Down => {
                self.env_wizard.provider_focus = next_focus(self.env_wizard.provider_focus, true);
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.env_wizard.provider_focus = next_focus(self.env_wizard.provider_focus, false);
            }
            KeyCode::Char('s')
                if key
                    .modifiers
                    .contains(ratatui::crossterm::event::KeyModifiers::CONTROL) =>
            {
                self.activate_provider_button(field_count);
            }
            KeyCode::Enter => {
                if self.env_wizard.provider_focus >= field_count {
                    self.activate_provider_button(self.env_wizard.provider_focus - field_count);
                } else {
                    self.env_wizard.provider_focus =
                        next_focus(self.env_wizard.provider_focus, true);
                }
            }
            KeyCode::Char(ch) if self.env_wizard.provider_focus < field_count => {
                if !ch.is_control() {
                    self.env_wizard.provider_fields[self.env_wizard.provider_focus].append(ch);
                }
            }
            KeyCode::Backspace if self.env_wizard.provider_focus < field_count => {
                self.env_wizard.provider_fields[self.env_wizard.provider_focus].backspace();
            }
            _ => {}
        }
    }

    fn activate_provider_button(&mut self, button: usize) {
        match button {
            0 => {
                let args = envproviders::get_args(&self.env_wizard.provider);
                for (idx, arg) in args.iter().enumerate() {
                    if arg.required
                        && self
                            .env_wizard
                            .provider_fields
                            .get(idx)
                            .map(|f| f.value.is_empty())
                            .unwrap_or(true)
                    {
                        let go_name =
                            if self.env_wizard.provider == "password" && arg.id == "password" {
                                ""
                            } else {
                                arg.name
                            };
                        self.show_error(format!("{go_name} is required"));
                        return;
                    }
                }
                if self.env_wizard.provider == "password" {
                    let password = self
                        .env_wizard
                        .provider_fields
                        .first()
                        .map(|f| f.value.clone())
                        .unwrap_or_default();
                    let confirm = self
                        .env_wizard
                        .provider_fields
                        .last()
                        .map(|f| f.value.clone())
                        .unwrap_or_default();
                    if password != confirm {
                        self.show_error("Passwords do not match");
                        return;
                    }
                    let policy = slv_core::input::PasswordPolicy::default();
                    if let Err(error) = policy.validate(&password) {
                        self.show_error(error);
                        return;
                    }
                }
                self.enter_new_env_confirm();
            }
            1 => self.env_wizard.step = 1,
            _ => self.go_back(),
        }
    }

    fn enter_new_env_confirm(&mut self) {
        self.env_wizard.step = 3;
        self.env_wizard.confirm_focus = 0;
    }

    fn handle_new_env_confirm_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        let total = 4usize; // checkbox + 3 buttons
        match key.code {
            KeyCode::Esc => {
                if self.env_wizard.provider == "direct" {
                    self.env_wizard.step = 1;
                } else {
                    self.env_wizard.step = 2;
                }
            }
            KeyCode::Tab | KeyCode::Down => {
                self.env_wizard.confirm_focus = (self.env_wizard.confirm_focus + 1) % total;
            }
            KeyCode::BackTab | KeyCode::Up => {
                self.env_wizard.confirm_focus = (self.env_wizard.confirm_focus + total - 1) % total;
            }
            KeyCode::Char(' ') if self.env_wizard.confirm_focus == 0 => {
                self.env_wizard.add_to_profile = !self.env_wizard.add_to_profile;
            }
            KeyCode::Enter => {
                if self.env_wizard.confirm_focus == 0 {
                    self.env_wizard.add_to_profile = !self.env_wizard.add_to_profile;
                } else {
                    match self.env_wizard.confirm_focus {
                        1 => self.create_new_environment(),
                        2 => {
                            if self.env_wizard.provider == "direct" {
                                self.env_wizard.step = 1;
                            } else {
                                self.env_wizard.step = 2;
                            }
                        }
                        _ => self.go_back(),
                    }
                }
            }
            KeyCode::Char('s')
                if key
                    .modifiers
                    .contains(ratatui::crossterm::event::KeyModifiers::CONTROL) =>
            {
                self.create_new_environment();
            }
            _ => {}
        }
    }

    fn create_new_environment(&mut self) {
        let name = self.env_wizard.name.trim().to_string();
        if name.is_empty() {
            self.show_error("Name is required");
            return;
        }
        let mut inputs = BTreeMap::new();
        let args = envproviders::get_args(&self.env_wizard.provider);
        for (idx, arg) in args.iter().enumerate() {
            if let Some(field) = self.env_wizard.provider_fields.get(idx) {
                let value = field.value.clone();
                if !value.is_empty() {
                    inputs.insert(arg.id.to_string(), value);
                }
            }
        }
        if self.env_wizard.provider == "password"
            && !inputs.contains_key("password")
            && let Ok(password) = std::env::var("SLV_ENV_SECRET_PASSWORD")
            && !password.is_empty()
        {
            inputs.insert("password".to_string(), password);
        }
        let tags: Vec<String> = self
            .env_wizard
            .tags
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        // Nobody should get a new key along with an error that could have been known before.
        let mut profile = None;
        if self.env_wizard.add_to_profile {
            match profiles::get_active_profile() {
                Ok(active) if active.is_push_supported() => profile = Some(active),
                Ok(active) => {
                    self.show_error(format!(
                        "Profile ({}) does not support adding environments",
                        active.name()
                    ));
                    return;
                }
                Err(error) => {
                    self.show_error(format!("Failed to get active profile: {error}"));
                    return;
                }
            }
        }
        let created: Result<(Environment, Option<SecretKey>), String> =
            if self.env_wizard.provider == "direct" {
                Environment::new(
                    &name,
                    &self.env_wizard.env_type,
                    self.env_wizard.quantum_safe,
                )
                .map(|(env, sk)| (env, Some(sk)))
                .map_err(|e| e.to_string())
            } else {
                envproviders::new_env(
                    &self.env_wizard.provider,
                    &name,
                    &self.env_wizard.env_type,
                    &inputs,
                    self.env_wizard.quantum_safe,
                )
                .map(|env| (env, None))
                .map_err(|e| e.to_string())
            };
        match created {
            Ok((mut env, secret_key)) => {
                if !self.env_wizard.email.is_empty() {
                    env.set_email(self.env_wizard.email.trim());
                }
                if !tags.is_empty() {
                    env.add_tags(&tags);
                }
                if self.env_wizard.env_type == USER
                    && let Err(error) = env.set_as_self()
                {
                    self.show_error(format!("Failed to set as self environment: {error}"));
                    return;
                }
                let secret_key_str = secret_key.map(|sk| sk.to_slv_string());
                // It exists in any case, so the result has to be shown.
                if let Some(mut profile) = profile
                    && let Err(error) = profile.put_env(env.clone())
                {
                    self.env_wizard.add_to_profile = false;
                    self.show_error(format!(
                        "The environment was created, but not added to the profile {}: {error}\n\nYou can add it later with its EDS.",
                        profile.name()
                    ));
                }
                if let Ok(eds) = envproviders::shareable_definition(&env)
                    && !self.isolated
                {
                    clipboard::write(&eds);
                }
                self.env_wizard.created = Some(env);
                self.env_wizard.secret_key = secret_key_str;
                self.refresh_ui_context();
                self.env_wizard.step = 4;
                self.env_wizard.result_selected = 0;
                self.env_wizard.result_buttons_focus = 0;
                self.env_wizard.result_field_focus = 0;
            }
            Err(error) => self.show_error(format!("Failed to create environment: {error}")),
        }
    }

    fn handle_new_env_result_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        let row_count = self.env_result_rows().len();
        match key.code {
            KeyCode::Esc => {
                self.go_back();
            }
            KeyCode::Tab => {
                if self.env_wizard.result_focus_buttons {
                    self.env_wizard.result_buttons_focus =
                        (self.env_wizard.result_buttons_focus + 1) % 3;
                } else {
                    self.env_wizard.result_focus_buttons = true;
                }
            }
            KeyCode::BackTab => {
                self.env_wizard.result_focus_buttons = false;
            }
            KeyCode::Up | KeyCode::Char('k') if !self.env_wizard.result_focus_buttons => {
                if self.env_wizard.result_selected > 0 {
                    self.env_wizard.result_selected -= 1;
                }
            }
            KeyCode::Down | KeyCode::Char('j') if !self.env_wizard.result_focus_buttons => {
                if self.env_wizard.result_selected + 1 < row_count {
                    self.env_wizard.result_selected += 1;
                }
            }
            KeyCode::Char('x') | KeyCode::Char('X') => self.toggle_reveal(),
            KeyCode::Char('c') | KeyCode::Char('C') if !self.env_wizard.result_focus_buttons => {
                let rows = self.env_result_rows();
                if let Some((label, value)) = rows.get(self.env_wizard.result_selected)
                    && !value.is_empty()
                {
                    clipboard::write(value);
                    self.set_message(format!("Copied {label} to clipboard"));
                }
            }
            KeyCode::Enter if self.env_wizard.result_focus_buttons => {
                match self.env_wizard.result_buttons_focus {
                    0 => {
                        self.env_wizard = NewEnvWizard::default();
                    }
                    1 => {
                        self.navigate_replace(Page::Environments);
                    }
                    _ => self.go_back(),
                }
            }
            KeyCode::Enter => {}
            _ => {}
        }
    }

    pub fn env_result_rows(&self) -> Vec<(String, String)> {
        let Some(env) = &self.env_wizard.created else {
            return Vec::new();
        };
        let mut rows = vec![
            ("Name".to_string(), env.name.clone()),
            ("Type".to_string(), env.env_type.clone()),
        ];
        if !env.email.is_empty() {
            rows.push(("Email".to_string(), env.email.clone()));
        }
        if !env.tags.is_empty() {
            rows.push(("Tags".to_string(), env.tags.join(", ")));
        }
        rows.push(("Public Key".to_string(), env.public_key.clone()));
        if let Ok(eds) = envproviders::shareable_definition(env) {
            rows.push(("EDS".to_string(), eds));
        }
        if !env.binding.is_empty() {
            rows.push(("Secret Binding".to_string(), env.binding.clone()));
        }
        if let Some(sk) = &self.env_wizard.secret_key {
            rows.push(("Secret Key".to_string(), sk.clone()));
        }
        rows
    }

    fn handle_vault_form_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::{KeyCode, KeyModifiers};
        self.vault_form_interacted = true;
        let Some(form) = self.vault_form.as_mut() else {
            return;
        };
        if key.code == KeyCode::Esc {
            self.go_back();
            return;
        }
        if key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.submit_vault_form();
            return;
        }
        if key.code == KeyCode::Tab {
            form.move_focus(true);
            let focus = form.focus;
            self.vault_form_help_focus = focus;
            self.vault_form_help_active = true;
            return;
        }
        if key.code == KeyCode::BackTab {
            form.move_focus(false);
            let focus = form.focus;
            self.vault_form_help_focus = focus;
            self.vault_form_help_active = true;
            return;
        }
        match form.focus {
            0 => {
                // Config form fields
                match key.code {
                    KeyCode::Up => form.config_field = (form.config_field + 2) % 3,
                    KeyCode::Down => form.config_field = (form.config_field + 1) % 3,
                    KeyCode::Char(ch) if !ch.is_control() => match form.config_field {
                        0 => {
                            form.name.push(ch);
                            if !form.editing {
                                form.file_name = format!("{}.slv.yaml", form.name);
                            }
                        }
                        1 => form.file_name.push(ch),
                        _ => form.namespace.push(ch),
                    },
                    KeyCode::Backspace => match form.config_field {
                        0 => {
                            form.name.pop();
                            if !form.editing {
                                form.file_name = if form.name.is_empty() {
                                    String::new()
                                } else {
                                    format!("{}.slv.yaml", form.name)
                                };
                            }
                        }
                        1 => {
                            form.file_name.pop();
                        }
                        _ => {
                            form.namespace.pop();
                        }
                    },
                    KeyCode::Enter if form.config_field < 2 => {
                        form.config_field += 1;
                    }
                    _ => {}
                }
            }
            1 => {
                // Options (new only): hash, quantum-safe
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        form.option_field = form.option_field.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if form.option_field < 1 {
                            form.option_field += 1;
                        }
                    }
                    KeyCode::Char(' ') | KeyCode::Enter => {
                        if form.option_field == 0 {
                            form.hash = !form.hash;
                        } else {
                            form.pq = !form.pq;
                        }
                    }
                    _ => {}
                }
            }
            2 => {
                // Grant access query
                match key.code {
                    KeyCode::Char(ch) if !ch.is_control() => {
                        form.access_query.push(ch);
                        self.update_vault_search_results();
                    }
                    KeyCode::Backspace => {
                        form.access_query.pop();
                        self.update_vault_search_results();
                    }
                    KeyCode::Enter => self.handle_vault_access_enter(),
                    KeyCode::Down => form.focus = if form.editing { 6 } else { 5 },
                    _ => {}
                }
            }
            3 => {
                if matches!(key.code, KeyCode::Char(' ') | KeyCode::Enter) {
                    if form.share_with_self {
                        self.set_share_with_self(false);
                    } else {
                        self.set_share_with_self(true);
                    }
                }
            }
            4 => {
                if matches!(key.code, KeyCode::Char(' ') | KeyCode::Enter) {
                    if form.share_with_k8s {
                        self.set_share_with_k8s(false);
                    } else {
                        self.set_share_with_k8s(true);
                    }
                }
            }
            5 => {
                let count = form.search_results.len().max(1);
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        form.search_selected = form.search_selected.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if form.search_selected + 1 < count {
                            form.search_selected += 1;
                        }
                    }
                    KeyCode::Enter => {
                        if let Some(env) = form
                            .search_results
                            .get(form.search_selected)
                            .and_then(|row| row.env.clone())
                        {
                            self.add_granted_env(env);
                        }
                    }
                    _ => {}
                }
            }
            6 => {
                let count = form.granted.len().max(1);
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        form.granted_selected = form.granted_selected.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if form.granted_selected + 1 < count {
                            form.granted_selected += 1;
                        }
                    }
                    KeyCode::Char('d') | KeyCode::Char('D') => {
                        if let Some(env) = form.granted.get(form.granted_selected).cloned() {
                            self.remove_granted_env(&env.public_key);
                        }
                    }
                    _ => {}
                }
            }
            7 => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                    self.submit_vault_form();
                }
            }
            _ => {}
        }
    }

    pub fn update_vault_search_results(&mut self) {
        let Some((editing, query, granted_keys)) = self.vault_form.as_ref().map(|form| {
            (
                form.editing,
                form.access_query.trim().to_string(),
                form.granted
                    .iter()
                    .map(|e| e.public_key.clone())
                    .collect::<Vec<_>>(),
            )
        }) else {
            return;
        };
        if query.is_empty() {
            if let Some(form) = self.vault_form.as_mut() {
                form.search_results.clear();
                form.search_selected = 0;
            }
            return;
        }
        let profile = if self.isolated {
            None
        } else {
            profiles::get_active_profile().ok()
        };
        let Some(profile) = profile else {
            let secondary = if editing {
                "Enter a public key directly to grant access"
            } else {
                "Enter an SLV public key directly and press Enter"
            };
            if let Some(form) = self.vault_form.as_mut() {
                form.search_results = vec![VaultSearchRow {
                    label: "No active profile".to_string(),
                    secondary: secondary.to_string(),
                    env: None,
                }];
                form.search_selected = 0;
            }
            return;
        };
        let upper = query.to_ascii_uppercase();
        let mut error_message: Option<String> = None;
        let mut matched: Vec<Environment>;
        if upper.starts_with("SLV_") && upper.contains("PK_") {
            match profile.list_envs() {
                Ok(envs) => {
                    matched = envs.into_iter().filter(|e| e.public_key == query).collect();
                }
                Err(error) => {
                    error_message = Some(format!("Error listing environments: {error}"));
                    matched = Vec::new();
                }
            }
            if error_message.is_none() && matched.is_empty() {
                if let Some(form) = self.vault_form.as_mut() {
                    form.search_results = vec![VaultSearchRow {
                        label: "❌ Environment not found in the profile".to_string(),
                        secondary: String::new(),
                        env: None,
                    }];
                    form.search_selected = 0;
                }
                return;
            }
        } else {
            match profile.search_envs(&[&query]) {
                Ok(envs) => matched = envs,
                Err(error) => {
                    error_message = Some(format!("Error searching environments: {error}"));
                    matched = Vec::new();
                }
            }
        }
        if error_message.is_some() {
            if let Some(form) = self.vault_form.as_mut() {
                form.search_results = vec![VaultSearchRow {
                    label: String::new(),
                    secondary: String::new(),
                    env: None,
                }];
                form.search_selected = 0;
            }
        } else {
            matched.sort_by(|a, b| a.name.cmp(&b.name));
            let rows = matched
                .into_iter()
                .map(|env| {
                    if granted_keys.iter().any(|k| k == &env.public_key) {
                        VaultSearchRow {
                            label: "✅ Environment already has access".to_string(),
                            secondary: format!("Name: {} | Type: {}", env.name, env.env_type),
                            env: None,
                        }
                    } else {
                        VaultSearchRow {
                            label: format!("🔍 {}", env.name),
                            secondary: format!("Type: {} | Email: {}", env.env_type, env.email),
                            env: Some(env),
                        }
                    }
                })
                .collect();
            if let Some(form) = self.vault_form.as_mut() {
                form.search_results = rows;
                form.search_selected = 0;
            }
        }
        if let Some(message) = error_message {
            self.show_error(message);
        }
    }

    pub fn handle_vault_access_enter(&mut self) {
        let Some(form) = self.vault_form.as_ref() else {
            return;
        };
        let query = form.access_query.trim().to_string();
        if query.is_empty() {
            return;
        }
        let upper = query.to_ascii_uppercase();
        if !(upper.starts_with("SLV_") && upper.contains("PK_")) {
            return;
        }
        match PublicKey::from_string(&query) {
            Ok(_) => {
                let profile = if self.isolated {
                    None
                } else {
                    profiles::get_active_profile().ok()
                };
                let had_profile = profile.is_some();
                let env = profile
                    .as_ref()
                    .and_then(|p| p.list_envs().ok())
                    .and_then(|envs| envs.into_iter().find(|e| e.public_key == query))
                    .unwrap_or_else(|| Environment {
                        public_key: query.clone(),
                        name: "No information".to_string(),
                        email: "Unknown".to_string(),
                        env_type: SERVICE.to_string(),
                        tags: vec!["no-information".to_string(), "manual-entry".to_string()],
                        binding: String::new(),
                    });
                self.add_granted_env(env);
                if had_profile && let Some(form) = self.vault_form.as_mut() {
                    form.access_query.clear();
                    form.search_results.clear();
                    form.search_selected = 0;
                }
            }
            Err(error) => self.show_error(format!("Invalid public key format: {error}")),
        }
    }

    pub fn add_granted_env(&mut self, env: Environment) {
        if let Some(form) = self.vault_form.as_mut()
            && !form.granted.iter().any(|e| e.public_key == env.public_key)
        {
            if env.env_type == USER
                && if self.isolated {
                    None
                } else {
                    Environment::get_self()
                }
                .map(|s| s.public_key == env.public_key)
                .unwrap_or(false)
            {
                form.share_with_self = true;
            }
            self.put_on_access_list(env);
        }
        self.update_vault_search_results();
    }

    /// Whoever gets access, the root environment of the profile gets it too.
    fn put_on_access_list(&mut self, env: Environment) {
        let root = match self.vault_form.as_ref() {
            Some(form) if !form.has_offered_root && !self.isolated => profiles::get_active_root(),
            _ => Ok(None),
        };
        let Some(form) = self.vault_form.as_mut() else {
            return;
        };
        form.has_offered_root |= root.is_ok();
        for env in std::iter::once(env).chain(root.iter().flatten().cloned()) {
            if !form.granted.iter().any(|e| e.public_key == env.public_key) {
                form.granted.push(env);
            }
        }
        if !form.editing {
            form.granted.sort_by(|a, b| a.name.cmp(&b.name));
        }
        if let Err(error) = root {
            self.show_error(format!("The root environment can't be read: {error}"));
        }
    }

    pub fn remove_granted_env(&mut self, public_key: &str) {
        let self_env = if self.isolated {
            None
        } else {
            Environment::get_self()
        };
        let k8s_key = self
            .vault_form
            .as_ref()
            .and_then(|f| f.k8s_env.as_ref())
            .map(|e| e.public_key.clone());
        if let Some(form) = self.vault_form.as_mut() {
            form.granted.retain(|e| e.public_key != public_key);
            if self_env
                .as_ref()
                .is_some_and(|se| se.public_key == public_key)
            {
                form.share_with_self = false;
            }
            if k8s_key.as_deref() == Some(public_key) {
                form.share_with_k8s = false;
                form.k8s_env = None;
            }
        }
        self.update_vault_search_results();
    }

    pub fn set_share_with_self(&mut self, checked: bool) {
        if checked {
            let Some(env) = (if self.isolated {
                None
            } else {
                Environment::get_self()
            }) else {
                self.show_error("No self environment registered");
                return;
            };
            if let Some(form) = self.vault_form.as_mut() {
                form.share_with_self = true;
                self.put_on_access_list(env);
            }
        } else if let Some(form) = self.vault_form.as_mut() {
            form.share_with_self = false;
            if let Some(se) = if self.isolated {
                None
            } else {
                Environment::get_self()
            } {
                form.granted.retain(|e| e.public_key != se.public_key);
            }
        }
        self.update_vault_search_results();
    }

    pub fn set_share_with_k8s(&mut self, checked: bool) {
        if checked {
            let namespace = session::get_cluster_namespace();
            match session::get_cluster_public_key(true) {
                Ok(public_key_str) => {
                    match PublicKey::from_string(&public_key_str) {
                        Ok(_) => {
                            let env = profiles::get_active_profile()
                                .ok()
                                .and_then(|p| p.get_env(&public_key_str).ok().flatten())
                                .unwrap_or_else(|| Environment {
                                    public_key: public_key_str.clone(),
                                    name: "No information".to_string(),
                                    email: "Unknown".to_string(),
                                    env_type: SERVICE.to_string(),
                                    tags: vec![
                                        "kubernetes".to_string(),
                                        "context".to_string(),
                                        namespace.clone(),
                                        "no-information".to_string(),
                                    ],
                                    binding: String::new(),
                                });
                            if let Some(form) = self.vault_form.as_mut() {
                                form.share_with_k8s = true;
                                form.k8s_env = Some(env.clone());
                                self.put_on_access_list(env);
                            }
                        }
                        Err(error) => {
                            self.show_error(format!("Failed to get K8s environment: invalid public key from K8s: {error}"));
                        }
                    }
                }
                Err(error) => {
                    self.show_error(format!("Failed to get K8s environment: {error}"));
                }
            }
        } else if let Some(form) = self.vault_form.as_mut() {
            form.share_with_k8s = false;
            if let Some(k8s) = form.k8s_env.take() {
                form.granted.retain(|e| e.public_key != k8s.public_key);
            }
        }
        self.update_vault_search_results();
    }

    fn handle_system_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.system_selected = self.system_selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.system_selected < 3 {
                    self.system_selected += 1;
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.set_message("Refreshed system information");
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                clipboard::write(&self.system_info_text());
                self.set_message("Copied system info to clipboard");
            }
            KeyCode::Char('h') | KeyCode::Char('H') => self.navigate(Page::Help),
            KeyCode::Enter => match self.system_selected {
                0 => self.set_message("Refreshed system information"),
                1 => {
                    clipboard::write(&self.system_info_text());
                    self.set_message("Copied system info to clipboard");
                }
                2 => self.navigate(Page::Help),
                _ => self.confirm_reset(),
            },
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => self.go_back(),
            _ => {}
        }
    }

    fn confirm_reset(&mut self) {
        let mut msg = "Are you sure you want to reset the local SLV installation?\n\nThis removes all local profiles, environments, keys and settings. Remote profile data is not affected.".to_string();
        if let Some(self_env) = if self.isolated {
            None
        } else {
            Environment::get_self()
        } && let Ok(eds) = self_env.to_def_str(true)
        {
            msg.push_str(&format!(
                "\n\nYou have a registered self environment. Back it up before continuing:\n{eds}"
            ));
        }
        self.show_confirm(
            "Confirm Destructive Action",
            msg,
            "Reset",
            "Cancel",
            true,
            |app| {
                app.show_form(
                    FormModal::new(
                        FormKind::ResetConfirm,
                        "Reset Local SLV Installation",
                        vec![FormField::text("Type YES to confirm *", "")],
                    )
                    .buttons(&["Cancel", "Reset"]),
                );
            },
        );
    }

    fn handle_help_key(&mut self, key: ratatui::crossterm::event::KeyEvent) {
        use ratatui::crossterm::event::KeyCode;
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => self.go_back(),
            KeyCode::Up | KeyCode::Char('k') => {
                self.help_scroll = self.help_scroll.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => self.help_scroll += 1,
            KeyCode::PageUp => self.help_scroll = self.help_scroll.saturating_sub(10),
            KeyCode::PageDown => self.help_scroll += 10,
            KeyCode::Home => self.help_scroll = 0,
            _ => {}
        }
    }

    pub fn show_context_help(&mut self) {
        let (title, body) = context_help(self.page);
        let body = format!("{body}\n\nF1: Full help page    Esc: Close this help    q: Back");
        self.show_text(title, &body, true);
    }

    pub fn finish_external_command(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => self.set_message("Command completed"),
            Err(error) => self.show_error(format!("Command failed: {error}")),
        }
        if let Some(path) = self.vault.as_ref().map(|v| v.0.clone()) {
            self.refresh_current_vault(&path);
        }
    }

    pub fn system_info_rows(&self) -> Vec<(String, String)> {
        let built_at = crate::render::format_built_at(config::COMMIT_DATE);
        let profile_count = if self.isolated {
            "unavailable".to_string()
        } else {
            self.cached_profile_count
                .map(|count| count.to_string())
                .unwrap_or_else(|| "unavailable".to_string())
        };
        let active = self.active_profile_name().unwrap_or_default();
        let active_display = if active.is_empty() { "-" } else { &active };
        let self_env = self.self_environment();
        let self_desc = match self_env {
            None => "none".to_string(),
            Some(env) => {
                if env.name.is_empty() {
                    "registered".to_string()
                } else {
                    format!("{} ({})", env.name, env.env_type)
                }
            }
        };
        vec![
            ("Version".to_string(), config::VERSION_NO_PREFIX.to_string()),
            ("Git Commit".to_string(), value_or_dash(config::FULL_COMMIT)),
            ("Built At".to_string(), value_or_dash(&built_at)),
            ("Release".to_string(), value_or_dash(config::RELEASE_URL)),
            (
                "Platform".to_string(),
                format!("{}/{}", config::os_name(), config::arch_name()),
            ),
            (
                "Rust Version".to_string(),
                config::RUST_VERSION
                    .split_whitespace()
                    .next()
                    .unwrap_or(config::RUST_VERSION)
                    .to_string(),
            ),
            (
                "App Data Dir".to_string(),
                config::get_app_data_dir()
                    .map_or_else(|_| "-".into(), |dir| dir.display().to_string()),
            ),
            (
                "Profiles".to_string(),
                format!("{profile_count} (active: {active_display})"),
            ),
            ("Self Environment".to_string(), self_desc),
            (
                "TUI Motion".to_string(),
                if self.motion_enabled {
                    "enabled"
                } else {
                    "disabled"
                }
                .to_string(),
            ),
        ]
    }

    fn system_info_text(&self) -> String {
        self.system_info_rows()
            .into_iter()
            .map(|(k, v)| format!("{k}: {v}\n"))
            .collect()
    }
}

/// What a row about an environment may show. The binding opens the environment together with a
/// password or a key service, and the definition string carries it along.
pub fn env_value<'a>(env: &Environment, label: &str, value: &'a str, revealed: bool) -> &'a str {
    let secret = match label {
        "Secret Key" | "Secret Binding" => true,
        "EDS" => envproviders::has_shareable_binding(env),
        _ => false,
    };
    if secret && !revealed {
        CONCEALED
    } else {
        value
    }
}

pub fn format_env_details(env: &Environment, revealed: bool) -> String {
    let eds = envproviders::shareable_definition(env);
    let mut out = String::new();
    out.push_str(&format!(
        "Name: {}\n",
        if env.name.is_empty() {
            "Unnamed"
        } else {
            &env.name
        }
    ));
    out.push_str(&format!("Type: {}\n", env.env_type));
    if !env.email.is_empty() {
        out.push_str(&format!("Email: {}\n", env.email));
    }
    if !env.tags.is_empty() {
        out.push_str(&format!("Tags: {}\n", env.tags.join(", ")));
    }
    out.push_str(&format!("Public Key: {}\n", env.public_key));
    if !env.binding.is_empty() {
        out.push_str(&format!(
            "Secret Binding: {}\n",
            env_value(env, "Secret Binding", &env.binding, revealed)
        ));
    }
    match eds {
        Ok(eds) => out.push_str(&format!("EDS: {}", env_value(env, "EDS", &eds, revealed))),
        Err(error) => out.push_str(&format!("EDS: error: {error}")),
    }
    out
}

fn value_or_dash(value: &str) -> String {
    if value.is_empty() {
        "-".to_string()
    } else {
        value.to_string()
    }
}

pub fn context_help(page: Page) -> (&'static str, &'static str) {
    match page {
        Page::Main => (
            "Main Menu Help",
            "Main Menu\n\n↑/↓ or j/k     Move selection\nEnter          Open selected item\nv p e s h      Vaults / Profiles / Environments / System / Help\n1–5            Jump to Vaults / Profiles / Environments / System / Help\n? or F1        Context help / full help page\nEsc or q       Quit\n\nRecent vaults appear below the menu when available.",
        ),
        Page::Vaults => (
            "Vault Browser Help",
            "Vault Browser\n\n↑/↓ or j/k     Navigate\nEnter or →     Open directory or vault\n← or Backspace Parent directory\nTab            Switch directories / vault files\na              New vault\ne              Edit selected vault\nd              Delete selected vault\nr              Refresh / rescan directory\n/              Filter vault files\nm              Actions (rename, recursive search, details summary)\n1–5            Jump to another section\nEsc or q       Back",
        ),
        Page::VaultView => (
            "Vault View Help",
            "Vault View\n\nTab             Switch Metadata / Access / Items tables\n↑/↓            Navigate rows\nEnter          View secret or accessor details\nx              Show / hide selected secret\nc              Copy selected secret value\na              Add secret (Items table)\ne              Edit secret (Items table) / Edit vault (Metadata or Access)\nd              Delete selected secret (Items table)\nh              History of the selected secret (Items table) or the vault\nl              Lock / unlock vault\nr              Reload vault\n/              Filter secrets (Items table)\nm              Actions\n1–5            Jump to another section\nEsc or q       Back to vault browser",
        ),
        Page::VaultHistory => (
            "Vault History Help",
            "Vault History\n\n↑/↓            Navigate, the newest commit comes first\nEnter          Show the changes of a commit\nh              Only the selected secret / the whole vault\nc              Copy the ID of the commit\nr              Reload, for example after a commit\n1–5            Jump to another section\nEsc or q       Back to the vault",
        ),
        Page::VaultCommit => (
            "Changes Help",
            "Changes to the Vault\n\n↑/↓            Navigate\nEnter          View an old value or an accessor\nx              Show / hide the old value\nc              Copy the old value\nb              Bring back the old value\nh              History of the selected secret\n1–5            Jump to another section\nEsc or q       Back to the history",
        ),
        Page::VaultEdit => (
            "Vault Edit Help",
            "Edit Vault\n\nTab / Shift+Tab  Next / previous section\n↑/↓              Move between fields in a section\nSpace            Toggle checkbox\nEnter            Activate button / add search result\nd                Remove selected environment from access list\nCtrl+S           Save changes\nEsc              Cancel / back",
        ),
        Page::VaultNew => (
            "New Vault Help",
            "New Vault\n\nTab / Shift+Tab  Next / previous section\n↑/↓              Move between fields in a section\nSpace            Toggle checkbox\nEnter            Search/add environment or activate button\nd                Remove selected environment from access list\nCtrl+S           Create vault\nEsc              Cancel / back",
        ),
        Page::Environments => (
            "Environments Help",
            "Environments\n\n↑/↓            Navigate results / fields\nEnter          View environment details (and Enter again to edit a field)\na              New environment wizard\ne              Edit selected environment (Name / Email / Tags)\nd              Delete selected environment from active profile\nx              Show / hide the secret binding\nc              Copy selected field / public key\n/              Focus search (name, email, tag, public key or EDS)\nr              Refresh list\nm              Actions (copy EDS, delete, root, self, K8s)\nTab            Switch panels / search\nBackspace/Esc  Back from details or EDS view\nEsc or q       Back to main menu",
        ),
        Page::NewEnvironment => (
            "New Environment Help",
            "New Environment Wizard\n\n↑/↓            Select provider / navigate\nEnter          Select / next / create\nTab            Next field or button\nSpace          Toggle checkbox\nCtrl+S         Submit current step\nx              Show / hide the secrets of the new environment\nc              Copy selected field of the new environment\nEsc            Previous step / cancel",
        ),
        Page::Profiles => (
            "Profiles Help",
            "Profiles\n\n↑/↓            Navigate\nEnter          Activate selected profile\na              New profile (git / http remote)\ns              Sync active profile\nd              Delete selected profile\nr              Refresh\nc              Copy profile name\n/              Filter profiles\nm              Actions menu\n1–5            Jump to another section\nEsc or q       Back to main menu",
        ),
        Page::System => (
            "System Help",
            "System\n\n↑/↓            Navigate actions\nEnter          Run selected action\nr              Refresh system information\nc              Copy system info to clipboard\n1–5            Jump to another section\nEsc or q       Back to main menu",
        ),
        Page::Help => ("Help", "Help\n\nEsc or q       Back to main menu"),
    }
}

pub const HELP_TEXT: &str = r#"SLV TUI Help

Global:
- 1: Vaults    2: Profiles    3: Environments    4: System    5: Help
- F1: Full help page
- ?: Contextual help for the current view
- Esc: Back / close modal
- q: Back one level (quits from main menu)
- Ctrl+C: Quit from anywhere
- Arrow keys or j/k: Navigate
- Enter: Select / open
- Tab / Shift+Tab: Switch panes or form fields
- Ctrl+V: Paste into form fields

Common list & table keys:
- a: Add / new          e: Edit
- d: Delete             c: Copy
- r: Refresh            /: Search or filter
- m: Actions menu       Space: Toggle
- x: Show / hide a secret

Secrets on the screen:
- Secrets stay concealed until you press x. They hide again after 10 seconds,
  when you move on, or when you press x once more.
- c copies a secret without showing it.

Main Menu:
- v: Vaults | p: Profiles | e: Environments | s: System | h: Help
- Enter: Open selected item

Vault Browser:
- Enter / →: Open directory or vault
- ← / Backspace: Parent directory
- Tab: Switch directories / vault files
- a: New vault | e: Edit vault | d: Delete vault | r: Refresh
- /: Filter vault files
- m: Actions (rename, recursive search, details summary, refresh)
- Recent vaults appear on the main menu for quick reopen

Vault View:
- Tab: Switch Metadata / Access / Items tables
- Enter: View secret or accessor details
- x: Show / hide selected secret
- c: Copy selected secret value
- a / e / d: Add / edit / delete secret (Items table)
- e: Edit vault metadata and access (Metadata or Access table)
- h: History of the selected secret (Items table) or of the whole vault
- l: Lock / unlock vault      r: Reload vault
- /: Filter secrets (Items table)
- m: Actions (import, export vault/selected secret, update metadata, K8s secret
     transform, ref, deref, run, edit metadata & access, grant K8s access)
- Esc / q: Back to vault browser

Vault History (for a vault in a Git repository):
- Enter: Show the changes of a commit
- h: Only the selected secret / the whole vault
- c: Copy the ID of the commit      r: Reload
- x / c (changes): Show or hide / copy an old value
- b (changes): Bring back an old value
- h (changes): History of the selected secret

Environments:
- Tab: Switch panels and search box
- Enter: View environment details
- Enter (details): Edit selected field (Name / Email / Tags)
- a: New environment wizard
- e: Edit selected environment (Name / Email / Tags)
- d: Delete selected environment from active profile
- c: Copy selected field / environment value / public key
- x: Show / hide the secret binding
- /: Focus search (name, email, tag, public key or SLV_EDS_)
- r: Refresh      m: Environment actions
- Actions menu: copy EDS, delete, set root, register self, show root/self/K8s
- Backspace / Esc: Back from details or EDS to search

Profiles:
- Enter: Activate selected profile
- a: New profile (git / http remote)
- s: Sync active profile
- d: Delete selected profile
- r: Refresh      c: Copy profile name      /: Filter      m: Actions

System:
- ↑/↓: Navigate actions
- Enter: Run selected action
- r: Refresh system info
- c: Copy system info
- Reset local installation is available in the Actions list (with confirmation)

Vault New / Edit & Forms:
- Tab / Shift+Tab: Next / previous field or button
- ↑/↓: Move between fields in multi-section forms
- Space: Toggle checkbox
- Enter: Next field / activate button
- Ctrl+S: Save / create / update (in forms)
- Esc: Cancel / back
- Enter: Search and add environment access

Modals:
- Esc: Close / cancel
- Tab: Move between fields and buttons
- Enter: Activate button
- Ctrl+S: Save form
- c (text viewers): Copy content to clipboard
- x (text viewers) or Ctrl+X (forms): Show / hide secrets

Appearance:
- Subtle transition effects and semantic colors are enabled by default.
- Set SLV_TUI_MOTION=off to disable animations and pulses.

For more information:
Visit slv.sh or use the 'slv --help' CLI commands."#;
