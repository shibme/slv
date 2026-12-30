//! What has happened to the open vault: a page with all commits, and one for a single commit, from
//! which old values can come back.

use crate::app::{App, CONCEALED, Page};
use crate::support::clipboard;
use crate::theme::{Palette, fg};
use crate::widgets::{TableCell, TableSpec, draw_table, put, wrap_text};
use chrono::{DateTime, FixedOffset, Local};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use slv_core::crypto::SecretKey;
use slv_core::history::{Commit, Entry, Event, History, ItemChange, ItemChangeKind};
use slv_core::history::{Names, VaultRepository};
use slv_core::vaults::{Vault, VaultError};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;
use unicode_width::UnicodeWidthStr;

/// Only a repository with very many commits takes longer. It then shows what was found.
const PATIENCE: Duration = Duration::from_secs(5);
/// How many lines a message can have on the page of its commit.
const MAX_MESSAGE: usize = 6;

/// What is known about the past of the open vault.
#[derive(Default)]
pub struct Past {
    known: Option<Known>,
    problem: Option<String>,
    /// It is read in the background, so nobody has to wait for a large repository.
    coming: Option<Receiver<Result<Option<Known>, String>>>,
    /// The page only shows the changes of this secret.
    secret: Option<String>,
    entries: Vec<Entry>,
    entry_selected: usize,
    /// The commit that has a page of its own at the moment, with all of its changes.
    opened: Option<Entry>,
    change_selected: usize,
    /// An old value that the user wants to see.
    shown: Option<String>,
}

struct Known {
    repository: VaultRepository,
    history: Arc<History>,
    names: Names,
    /// The commit that has led to the value of today. Nothing if that isn't committed yet.
    last_changes: BTreeMap<String, Option<Commit>>,
}

impl Known {
    fn read(file: &str, key: Option<&SecretKey>, has_names: bool) -> Result<Option<Self>, String> {
        let text = |error: VaultError| error.to_string();
        let Some(repository) = VaultRepository::find(file).map_err(text)? else {
            return Ok(None);
        };
        let history = repository.history(Some(PATIENCE), key).map_err(text)?;
        let names = match has_names {
            true => Names::of(history.readers()),
            false => Names::unknown(),
        };
        let last_changes = history.last_changes().into_iter();
        let last_changes = last_changes.map(|(name, entry)| (name.into(), entry.commit.clone()));
        Ok(Some(Self {
            last_changes: last_changes.collect(),
            repository,
            history,
            names,
        }))
    }
}

impl Past {
    /// Whether there is a commit with the vault. Without one, there is nothing to tell.
    pub fn is_known(&self) -> bool {
        let known = self.known.as_ref();
        known.is_some_and(|known| known.history.entries.iter().any(|e| e.commit.is_some()))
    }

    /// Who has given a secret its value of today.
    pub fn last_author(&self, name: &str) -> &str {
        let known = self.known.as_ref();
        match known.and_then(|known| known.last_changes.get(name)) {
            Some(Some(commit)) => &commit.author,
            Some(None) => "not committed yet",
            None => "",
        }
    }

    /// The same with the time and the commit.
    pub fn last_change(&self, name: &str) -> Option<String> {
        let commit = self.known.as_ref()?.last_changes.get(name)?;
        let commit = commit.as_ref().filter(|_| self.is_known())?;
        let (when, id) = (time(&commit.date), &commit.short_id);
        Some(format!("{} at {when} ({id})", commit.author))
    }

    pub fn is_coming(&self) -> bool {
        self.coming.is_some()
    }

    fn choose(&mut self, secret: Option<String>) {
        let id = self.entries.get(self.entry_selected).map(id_of);
        let history = self.known.as_ref().map(|known| &known.history);
        self.entries = match (history, &secret) {
            (Some(history), Some(secret)) => history.of_item(secret),
            (Some(history), None) => history.entries.clone(),
            (None, _) => Vec::new(),
        };
        self.secret = secret;
        // The commit that was selected stays selected.
        let place = |id| self.entries.iter().position(|entry| id_of(entry) == id);
        self.entry_selected = id.and_then(place).unwrap_or(0);
    }

    fn title(&self) -> String {
        match &self.secret {
            Some(secret) => format!("History of {secret}"),
            None => "History".to_string(),
        }
    }
}

/// Nothing stands for what isn't committed yet.
fn id_of(entry: &Entry) -> Option<String> {
    entry.commit.as_ref().map(|commit| commit.id.clone())
}

fn time(date: &DateTime<FixedOffset>) -> String {
    let date = date.with_timezone(&Local);
    date.format("%d-%b-%Y %H:%M:%S").to_string()
}

fn when(entry: &Entry) -> String {
    let commit = entry.commit.as_ref();
    commit.map_or("Not committed yet".to_string(), |commit| time(&commit.date))
}

impl App {
    /// Starts to read the history of the open vault. Until it is there, the one from before stays.
    pub fn read_history(&mut self) {
        let Some((path, vault, _)) = &self.vault else {
            return;
        };
        // With the key, it is clear which values have changed together with the key of the vault.
        let key = (!vault.is_locked()).then(|| self.secret_key().ok());
        let (path, has_names) = (path.clone(), !self.isolated);
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            // Nobody waits for it any more if the user has gone on to another vault.
            let _ = sender.send(Known::read(&path, key.flatten().as_ref(), has_names));
        });
        self.past.coming = Some(receiver);
    }

    /// Takes the history as soon as it is there.
    pub fn receive_history(&mut self) {
        let Some(coming) = &self.past.coming else {
            return;
        };
        let result = match coming.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("the history can't be read".to_string()),
        };
        self.past.coming = None;
        self.past.problem = None;
        self.past.known = result.unwrap_or_else(|problem| {
            self.past.problem = Some(problem);
            None
        });
        self.past.choose(self.past.secret.clone());
        if let Some(id) = self.past.opened.take().as_ref().map(id_of)
            && !self.open_entry(&id)
            && self.page == Page::VaultCommit
        {
            self.go_back();
        }
    }

    /// Shows the history of the selected secret, or of the whole vault if none is selected.
    pub fn open_history(&mut self) {
        let items = self.visible_vault_items();
        let item = items.get(self.vault_item_selected.saturating_sub(1));
        let item = item.filter(|_| self.vault_view_focus == 2);
        self.past.entry_selected = 0;
        self.past.entries.clear();
        self.past.choose(item.map(|item| item.name.clone()));
        self.navigate(Page::VaultHistory);
    }

    pub fn history_title(&self) -> String {
        match (self.page, &self.past.opened) {
            (Page::VaultCommit, Some(Entry { commit, .. })) => match commit {
                Some(commit) => format!("History › {}", commit.short_id),
                None => "History › Not committed yet".to_string(),
            },
            _ => self.past.title(),
        }
    }

    pub fn history_help(&self) -> String {
        match self.page {
            Page::VaultCommit => format!(
                "Changes: ↑/↓ Navigate | Enter: View | {} | c: Copy | b: Bring back | h: Its history | Esc: Back",
                self.reveal_hint()
            ),
            _ => {
                let scope = match (&self.past.secret, self.selected_secret()) {
                    (Some(_), _) => " | h: Whole vault".to_string(),
                    (None, Some(name)) => format!(" | h: Only {name}"),
                    (None, None) => String::new(),
                };
                format!(
                    "History: ↑/↓ Navigate | Enter: Show changes | c: Copy commit ID | r: Reload | Esc: Back{scope}"
                )
            }
        }
    }

    /// If the selected commit is about a single secret, that one.
    fn selected_secret(&self) -> Option<&str> {
        let entry = self.past.entries.get(self.past.entry_selected)?;
        let mut items = entry.items();
        let first = items.next()?;
        items.next().is_none().then_some(&*first.name)
    }

    pub fn handle_history_key(&mut self, key: KeyEvent) {
        let past = &mut self.past;
        if move_selection(key.code, &mut past.entry_selected, past.entries.len()) {
            return;
        }
        match key.code {
            KeyCode::Esc => self.go_back(),
            KeyCode::Enter => self.open_commit(),
            KeyCode::Char('r' | 'R') => self.read_history(),
            KeyCode::Char('h' | 'H') => {
                let secret = match &self.past.secret {
                    Some(_) => None,
                    None => self.selected_secret().map(str::to_string),
                };
                self.past.choose(secret);
            }
            KeyCode::Char('c' | 'C') => {
                let entry = self.past.entries.get(self.past.entry_selected);
                if let Some(id) = entry.and_then(id_of) {
                    clipboard::write(&id);
                    self.set_message("Copied the ID of the commit");
                }
            }
            _ => {}
        }
    }

    /// Shows the selected commit with everything that has changed there.
    fn open_commit(&mut self) {
        let entry = self.past.entries.get(self.past.entry_selected);
        let Some(id) = entry.map(id_of) else {
            return;
        };
        self.past.change_selected = 0;
        if self.open_entry(&id) {
            let changes = self.past.opened.iter().flat_map(|entry| &entry.changes);
            let place = changes.into_iter().position(|change| match &change.event {
                Event::Item(item) => Some(&item.name) == self.past.secret.as_ref(),
                _ => false,
            });
            self.past.change_selected = place.unwrap_or(0);
            self.navigate(Page::VaultCommit);
        }
    }

    /// Finds out what the page of a commit shows. Returns false if there is no such commit.
    fn open_entry(&mut self, id: &Option<String>) -> bool {
        let Some(known) = &self.past.known else {
            return false;
        };
        let mut entries = known.history.entries.iter();
        let Some(entry) = entries.find(|entry| id_of(entry) == *id) else {
            return false;
        };
        let changes = entry.in_order(&known.names).into_iter().cloned();
        let entry = Entry {
            commit: entry.commit.clone(),
            changes: changes.collect(),
        };
        let last = entry.changes.len().saturating_sub(1);
        self.past.change_selected = self.past.change_selected.min(last);
        self.past.opened = Some(entry);
        true
    }

    pub fn handle_commit_key(&mut self, key: KeyEvent) {
        let past = &mut self.past;
        let count = past.opened.as_ref().map_or(0, |entry| entry.changes.len());
        if move_selection(key.code, &mut past.change_selected, count) {
            return;
        }
        match key.code {
            KeyCode::Esc => self.go_back(),
            KeyCode::Enter => self.show_change(),
            KeyCode::Char('x' | 'X') => self.reveal_old_value(),
            KeyCode::Char('c' | 'C') => self.copy_old_value(),
            KeyCode::Char('b' | 'B') => self.ask_to_bring_back(),
            KeyCode::Char('h' | 'H') => {
                if let Some(item) = self.selected_item() {
                    self.past.choose(Some(item.name));
                    self.go_back();
                }
            }
            _ => {}
        }
    }

    fn selected_event(&self) -> Option<&Event> {
        let changes = &self.past.opened.as_ref()?.changes;
        Some(&changes.get(self.past.change_selected)?.event)
    }

    /// The selected change of a secret. If something else is selected, it says so.
    fn selected_item(&mut self) -> Option<ItemChange> {
        if let Some(Event::Item(item)) = self.selected_event() {
            return Some(item.clone());
        }
        self.set_message("Only secrets have a value");
        None
    }

    /// The vault as it was when it had the value of a change.
    fn vault_with(&self, item: &ItemChange) -> Result<Vault, String> {
        let (Some(known), Some((path, ..))) = (&self.past.known, &self.vault) else {
            return Err("the history isn't there any more".to_string());
        };
        let vault = match &item.commit {
            Some(commit) => known.repository.vault_at(commit),
            None => Vault::open(path),
        };
        vault.map_err(|error| error.to_string())
    }

    /// Opens a vault from the past with the key of the user.
    fn unlock_old(&self, old: &Vault) -> Result<(), String> {
        if self.vault_kept_locked {
            return Err("You have locked this vault. Press l on its page to unlock it.".into());
        }
        let Some(known) = &self.past.known else {
            return Err("the history isn't there any more".to_string());
        };
        let result = known.repository.unlock(old, &self.secret_key()?);
        result.map_err(|error| match error {
            VaultError::NotAccessible => {
                "Your environment can't open the vault as it was then.".to_string()
            }
            error => error.to_string(),
        })
    }

    fn old_value(&self, item: &ItemChange) -> Result<String, String> {
        if let Some(value) = &item.plaintext {
            return Ok(value.clone());
        }
        let old = self.vault_with(item)?;
        self.unlock_old(&old)?;
        let value = old.get(&item.name).and_then(|item| item.value_string());
        value.map_err(|error| error.to_string())
    }

    fn reveal_old_value(&mut self) {
        if self.is_revealed() {
            self.toggle_reveal();
            return;
        }
        let Some(item) = self.selected_item().filter(|item| item.plaintext.is_none()) else {
            return;
        };
        match self.old_value(&item) {
            Ok(value) => {
                self.past.shown = Some(value);
                self.toggle_reveal();
            }
            Err(error) => self.show_error(error),
        }
    }

    fn copy_old_value(&mut self) {
        if let Some(Event::Access { reader, .. }) = self.selected_event() {
            clipboard::write(&reader.to_slv_string().unwrap_or_default());
            self.set_message("Copied accessor public key");
        } else if let Some(item) = self.selected_item() {
            match self.old_value(&item) {
                Ok(value) => {
                    clipboard::write(&value);
                    self.set_message(format!("Copied the old value of '{}'", item.name));
                }
                Err(error) => self.show_error(error),
            }
        }
    }

    fn show_change(&mut self) {
        let Some(entry) = self.past.opened.clone() else {
            return;
        };
        let Some(change) = entry.changes.get(self.past.change_selected) else {
            return;
        };
        let names = self.past.known.as_ref().map(|known| &known.names);
        let subject = names.and_then(|names| change.subject(names));
        let what = Vec::from_iter([Some(change.label()), subject].into_iter().flatten());
        let mut lines = vec![what.join(": "), format!("When: {}", when(&entry))];
        if let Some(commit) = &entry.commit {
            lines.push(format!("Who: {} <{}>", commit.author, commit.email));
            lines.push(format!("Commit: {}", commit.id));
        }
        match &change.event {
            Event::Item(item) => match self.old_value(item) {
                Ok(value) => {
                    lines.push("Value:".to_string());
                    self.show_details("Change", lines, value, item.plaintext.is_none());
                }
                Err(error) => self.show_error(error),
            },
            Event::Access { reader, .. } => {
                lines.push("Public Key:".to_string());
                let key = reader.to_slv_string().unwrap_or_default();
                self.show_details("Change", lines, key, false);
            }
            _ => self.show_text("Change", lines.join("\n"), true),
        }
    }

    fn ask_to_bring_back(&mut self) {
        let Some(item) = self.selected_item() else {
            return;
        };
        let old = match self.vault_with(&item) {
            Ok(old) => old,
            Err(error) => return self.show_error(error),
        };
        let (Some(known), Some((_, vault, _))) = (&self.past.known, &self.vault) else {
            return;
        };
        let names = [item.name];
        let name = &names[0];
        let today = vault.spec.data.get(name);
        if today == old.spec.data.get(name) {
            self.show_info(format!("'{name}' has this value already."));
            return;
        }
        let commit = self.past.opened.as_ref().and_then(|e| e.commit.as_ref());
        let date = commit.map(|commit| time(&commit.date)).unwrap_or_default();
        let mut question = match item.kind {
            ItemChangeKind::Removed => {
                format!("Bring back the value that '{name}' had before {date}?")
            }
            _ => format!("Bring back the value of '{name}' from {date}?"),
        };
        if today.is_some() {
            question += "\n\nIt replaces the value of today.";
            if known.history.is_only_in_file(name) {
                question += " That one isn't in any commit, so nobody can get it back.";
            }
        }
        let former = known.repository.former_readers(&old, &names, vault);
        let former = former.unwrap_or_default();
        if !former.is_empty() {
            let who = former.iter().map(|reader| known.names.name_of(reader));
            question += &format!(
                "\n\nWhoever has lost access may still know it: {}. A new value is safer.",
                who.collect::<Vec<_>>().join(", ")
            );
        }
        self.show_confirm(
            "Bring Back a Secret",
            question,
            "Bring Back",
            "Cancel",
            false,
            move |app| match app.bring_back(&names, &old) {
                Ok(()) => app.show_info(format!("✅ Success: '{}' has its old value.", names[0])),
                Err(error) => app.show_error(error),
            },
        );
    }

    fn bring_back(&mut self, names: &[String], old: &Vault) -> Result<(), String> {
        let path = self.vault.as_ref().map(|(path, ..)| path.clone());
        let path = path.ok_or("the vault isn't open any more")?;
        // Somebody may have changed the file since it was read.
        let mut vault = Vault::open(&path).map_err(|error| error.to_string())?;
        let mut result = vault.restore(names, old);
        if result == Err(VaultError::Locked) {
            self.unlock_old(old)?;
            result = vault.restore(names, old);
        }
        result.map_err(|error| error.to_string())?;
        self.refresh_current_vault(&path);
        Ok(())
    }
}

/// Moves up or down in a table. Returns whether the key is for that.
fn move_selection(key: KeyCode, selected: &mut usize, count: usize) -> bool {
    let last = count.saturating_sub(1);
    *selected = match key {
        KeyCode::Up | KeyCode::Char('k') => selected.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => (*selected + 1).min(last),
        KeyCode::PageUp => selected.saturating_sub(10),
        KeyCode::PageDown => (*selected + 10).min(last),
        KeyCode::Home => 0,
        KeyCode::End => last,
        _ => return false,
    };
    true
}

pub fn headers(p: &Palette, names: &[&str]) -> Vec<TableCell> {
    let style = fg(p.table_header).add_modifier(Modifier::BOLD);
    let names = names.iter();
    names.map(|name| TableCell::new(*name, style)).collect()
}

pub fn draw_history_page(buf: &mut Buffer, area: Rect, app: &App) {
    let (p, past) = (&app.palette, &app.past);
    let hint = match (&past.known, &past.problem) {
        _ if past.is_coming() => "Reading the history...".to_string(),
        (None, Some(problem)) => problem.clone(),
        (None, None) => VaultError::NoHistory.to_string(),
        (Some(known), _) => match (known.history.gap, &app.vault) {
            (Some(gap), Some((path, ..))) => gap.explain(path),
            _ if past.entries.is_empty() => "No changes found".to_string(),
            _ => String::new(),
        },
    };
    let mut hint = wrap_text(&hint, area.width.saturating_sub(2));
    hint.retain(|line| !line.is_empty());
    let hint_height = (hint.len() as u16).min(area.height / 2);
    let table_height = area.height - hint_height;
    let hint_color = if past.problem.is_some() {
        p.error
    } else {
        p.warning
    };
    for (line, y) in hint.iter().zip(area.y + table_height..area.bottom()) {
        put(buf, area.x + 1, y, area.width - 1, line, fg(hint_color));
    }
    let names = past.known.as_ref().map(|known| &known.names);
    let rows = past.entries.iter().map(|entry| {
        let commit = entry.commit.as_ref();
        let text = |text: fn(&Commit) -> &str| commit.map_or("", text).to_string();
        let what = names.map(|names| entry.summary(names).join(" · "));
        let when_color = if commit.is_some() {
            p.table_value
        } else {
            p.warning
        };
        vec![
            TableCell::new(when(entry), fg(when_color)),
            TableCell::new(text(|commit| &commit.author), fg(p.table_name)),
            TableCell::new(what.unwrap_or_default(), fg(p.accent_bright)),
            TableCell::new(text(|commit| &commit.short_id), fg(p.table_key)),
            TableCell::new(text(Commit::title), fg(p.table_value)),
        ]
    });
    let rows: Vec<_> = rows.collect();
    // What has changed is more important than the message, but the beginning of that stays.
    let width_of = |column: usize, most: u16| {
        let widths = rows
            .iter()
            .map(|row: &Vec<TableCell>| row[column].text.width());
        (widths.max().unwrap_or(0) as u16).min(most)
    };
    let others = 20 + width_of(1, 18) + width_of(3, 12) + width_of(4, 24).max(7);
    let table = TableSpec {
        headers: headers(p, &["When", "Who", "What", "Commit", "Message"]),
        max_widths: vec![20, 18, area.width.saturating_sub(others + 6).max(24), 12, 0],
        rows,
        expand_last: true,
    };
    let has_focus = app.overlay.is_none();
    draw_table(
        buf,
        Rect::new(area.x, area.y, area.width, table_height),
        &past.title(),
        if has_focus { p.focus } else { p.border },
        p.accent_bright,
        p,
        &table,
        past.entry_selected + 1,
        has_focus,
    );
}

pub fn draw_commit_page(buf: &mut Buffer, area: Rect, app: &App) {
    let (p, past) = (&app.palette, &app.past);
    let (Some(entry), Some(known)) = (&past.opened, &past.known) else {
        return;
    };
    let mut rows = vec![("When", when(entry))];
    if let Some(commit) = &entry.commit {
        rows.push(("Who", format!("{} <{}>", commit.author, commit.email)));
        rows.push(("Commit", commit.id.clone()));
        let lines = wrap_text(&commit.message, area.width.saturating_sub(12));
        for (index, line) in lines.into_iter().take(MAX_MESSAGE).enumerate() {
            rows.push((if index == 0 { "Message" } else { "" }, line));
        }
    }
    let height = (rows.len() as u16 + 2).min(area.height * 2 / 5);
    let rows = rows.into_iter().map(|(label, value)| {
        let label = TableCell::new(label, fg(p.table_label));
        vec![label, TableCell::new(value, fg(p.table_value))]
    });
    let table = TableSpec {
        headers: Vec::new(),
        rows: rows.collect(),
        max_widths: vec![8, 0],
        expand_last: true,
    };
    let above = Rect::new(area.x, area.y, area.width, height);
    draw_table(
        buf,
        above,
        "Commit",
        p.border,
        p.accent_bright,
        p,
        &table,
        0,
        false,
    );

    let has_focus = app.overlay.is_none();
    let shown = past.shown.as_ref();
    let shown = shown.filter(|_| has_focus && app.is_revealed());
    let rows = entry.changes.iter().enumerate().map(|(index, change)| {
        let shown = shown.filter(|_| index == past.change_selected);
        let (value, color) = match (&change.event, shown) {
            (Event::Item(item), shown) => match item.plaintext.as_ref().or(shown) {
                Some(value) => (value.clone(), p.table_value),
                None => (CONCEALED.to_string(), p.table_masked),
            },
            (Event::Access { reader, .. }, _) => {
                (reader.to_slv_string().unwrap_or_default(), p.table_key)
            }
            _ => (String::new(), p.table_value),
        };
        let subject = change.subject(&known.names).unwrap_or_default();
        vec![
            TableCell::new(change.label(), fg(p.accent_bright)),
            TableCell::new(subject, fg(p.table_name)),
            TableCell::new(value, fg(color)),
        ]
    });
    let table = TableSpec {
        headers: headers(p, &["What", "Name", "Value"]),
        rows: rows.collect(),
        max_widths: vec![36, 36, 0],
        expand_last: true,
    };
    draw_table(
        buf,
        Rect::new(area.x, area.y + height, area.width, area.height - height),
        "Changes",
        if has_focus { p.focus } else { p.border },
        p.accent_bright,
        p,
        &table,
        past.change_selected + 1,
        has_focus,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use slv_core::crypto::{KeyType, PublicKey};
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    /// A repository with a vault, and an app of somebody who can read it.
    struct Lab {
        dir: PathBuf,
        file: String,
        app: App,
    }

    fn new_key() -> (SecretKey, PublicKey) {
        let mut key = SecretKey::new(KeyType::Environment).unwrap();
        let public_key = key.public_key(false).unwrap();
        (key, public_key)
    }

    impl Lab {
        fn new(name: &str) -> Self {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/test-tmp")
                .join(format!("tui-history-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let mut lab = Self {
                file: dir.join("app.slv.yaml").to_str().unwrap().to_string(),
                dir,
                app: App::new_without_splash(),
            };
            let (key, public_key) = new_key();
            lab.app.isolated_key = Some(key);
            Vault::new(&lab.file, "app", "", false, false, &[public_key]).unwrap();
            lab.git(&["init", "--quiet"]);
            lab
        }

        fn git(&self, args: &[&str]) {
            let settings = ["user.name=Alice", "user.email=alice@example.com"];
            let settings = settings.iter().flat_map(|setting| ["-c", setting]);
            let mut command = Command::new("git");
            command.args(settings).args(args).current_dir(&self.dir);
            let result = command.env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
            assert!(result.status.success(), "{args:?}: {result:?}");
        }

        fn commit(&self, author: &str, day: u32, message: &str) {
            self.git(&["add", "--all"]);
            let author = format!("{author} <{}@example.com>", author.to_lowercase());
            let date = format!("2026-01-{day:02}T12:00:00");
            let author = ["--author", &author, "--date", &date, "--message", message];
            self.git(&[&["commit", "--quiet"][..], &author].concat());
        }

        fn vault(&self) -> Vault {
            let mut vault = Vault::open(&self.file).unwrap();
            vault
                .unlock(self.app.isolated_key.as_ref().unwrap())
                .unwrap();
            vault
        }

        /// Opens the vault, and waits for its history.
        fn open(&mut self) {
            self.app.open_vault(PathBuf::from(&self.file));
            self.wait();
        }

        fn wait(&mut self) {
            while self.app.past.is_coming() {
                thread::sleep(Duration::from_millis(5));
                self.app.tick();
            }
        }

        fn press(&mut self, keys: &str) {
            for key in keys.chars() {
                let code = match key {
                    '\n' => KeyCode::Enter,
                    '\t' => KeyCode::Tab,
                    '<' => KeyCode::Esc,
                    'v' => KeyCode::Down,
                    key => KeyCode::Char(key),
                };
                self.app.handle_key(code.into());
            }
        }

        fn screen(&self) -> String {
            let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
            terminal
                .draw(|frame| render::draw(frame, &self.app))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            let lines = buffer.content.chunks(120);
            let lines = lines.map(|line| line.iter().map(|cell| cell.symbol()).collect::<String>());
            lines.collect::<Vec<_>>().join("\n")
        }

        #[track_caller]
        fn shows(&self, texts: &[&str]) {
            let screen = self.screen();
            for text in texts {
                assert!(screen.contains(text), "{text:?} is missing:\n{screen}");
            }
        }

        /// The same for a dialog, wherever that breaks its lines.
        #[track_caller]
        fn says(&self, text: &str) {
            let screen = self.screen();
            let lines = screen.lines().filter_map(|line| line.split('║').nth(1));
            let words: Vec<_> = lines.flat_map(str::split_whitespace).collect();
            assert!(
                words.join(" ").contains(text),
                "{text:?} is missing:\n{screen}"
            );
        }

        #[track_caller]
        fn hides(&self, texts: &[&str]) {
            let screen = self.screen();
            for text in texts {
                assert!(!screen.contains(text), "{text:?} is there:\n{screen}");
            }
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            if !thread::panicking() {
                let _ = fs::remove_dir_all(&self.dir);
            }
        }
    }

    /// Alice has made the vault. Bob has changed one secret, and removed another.
    fn lab_with_history(name: &str) -> Lab {
        let mut lab = Lab::new(name);
        let mut vault = lab.vault();
        vault.put("API_KEY", b"first-value", true).unwrap();
        vault.put("GONE", b"gone-value", true).unwrap();
        vault.put("REGION", b"eu-central-1", false).unwrap();
        lab.commit("Alice", 5, "Add the vault");
        vault.put("API_KEY", b"second-value", true).unwrap();
        vault.put("REGION", b"eu-west-1", false).unwrap();
        vault.delete_item("GONE").unwrap();
        lab.commit("Bob", 6, "Rotate the key\n\nIt was too old.");
        lab.open();
        lab
    }

    #[test]
    fn everybody_sees_who_has_changed_what() {
        let mut lab = lab_with_history("pages");
        lab.shows(&["Changed By", "h: History"]);
        lab.press("h");
        assert_eq!(lab.app.page, Page::VaultHistory);
        lab.shows(&[
            "app.slv.yaml › History",
            "Bob",
            "Rotate the key",
            "Alice",
            "Add the vault",
        ]);
        lab.shows(&[
            "Changed: API_KEY, REGION · Removed: GONE",
            "Created · Access for",
        ]);
        lab.hides(&["It was too old"]);

        lab.press("\n");
        assert_eq!(lab.app.page, Page::VaultCommit);
        lab.shows(&[
            "Bob <bob@example.com>",
            "It was too old.",
            "06-Jan-2026 12:00:00",
        ]);
        // What isn't a secret can be read at once.
        lab.shows(&["eu-west-1", CONCEALED]);
        lab.hides(&["second-value", "gone-value"]);
        lab.press("x");
        lab.shows(&["second-value"]);
        lab.press("vv");
        lab.hides(&["second-value", "gone-value"]);
        lab.press("\n");
        lab.shows(&["Removed: GONE", "x Show"]);
        lab.hides(&["gone-value"]);
        lab.press("x");
        lab.shows(&["gone-value"]);
        lab.press("<");
        lab.hides(&["gone-value"]);
        lab.press("<");
        lab.press("v\n");
        lab.shows(&["Add the vault", "Created", "Access for", "eu-central-1"]);
        lab.press("x");
        lab.shows(&["Only secrets have a value"]);
        lab.press("<<");
        assert_eq!(lab.app.page, Page::VaultView);
    }

    #[test]
    fn a_secret_has_a_history_of_its_own() {
        let mut lab = lab_with_history("secret");
        lab.press("\t\tvh");
        lab.shows(&[
            "History of REGION",
            "h: Whole vault",
            "Changed: REGION",
            "Added: REGION",
        ]);
        lab.hides(&["API_KEY"]);
        // The commit has all changes, but this is the one that was asked for.
        lab.press("v\n\n");
        lab.shows(&["Added: REGION", "eu-central-1", "Alice <alice@example.com>"]);
        lab.press("<<h");
        lab.shows(&["Changed: API_KEY, REGION", "Add the vault"]);
        assert_eq!(lab.app.past.entry_selected, 1, "the commit stays selected");
        // A commit leads to the history of each of its secrets.
        lab.press("\nvvvh");
        lab.shows(&["History of GONE", "Added: GONE", "Removed: GONE"]);
        assert_eq!(lab.app.past.entry_selected, 1);
        lab.press("<");
        let selected = (lab.app.vault_view_focus, lab.app.vault_item_selected);
        assert_eq!(selected, (2, 2), "the vault is as it was before");
        lab.press("\n");
        lab.shows(&["Changed By: Bob at 06-Jan-2026 12:00:00 ("]);
    }

    #[test]
    fn old_values_come_back() {
        let mut lab = lab_with_history("restore");
        let value = |lab: &Lab, name: &str| lab.vault().get(name).unwrap().value_string();
        lab.press("h\nb");
        lab.says("'API_KEY' has this value already");
        lab.press("<vvb");
        lab.says("Bring back the value that 'GONE' had before 06-Jan-2026");
        lab.hides(&["It replaces"]);
        lab.press("n");
        assert!(!lab.vault().item_exists("GONE"), "nobody has agreed");
        lab.press("by");
        lab.says("'GONE' has its old value.");
        assert_eq!(value(&lab, "GONE").unwrap(), "gone-value");
        lab.wait();
        // The page still shows the same commit, although there is a newer change now.
        lab.press("<");
        lab.shows(&["Rotate the key", "Removed"]);
        lab.press("<");
        lab.shows(&["Not committed yet", "Added: GONE"]);
        lab.press("<");
        lab.shows(&["not committed yet"]);

        lab.press("\t\thv\nb");
        lab.says("Bring back the value of 'API_KEY' from 05-Jan-2026");
        lab.says("It replaces the value of today.");
        lab.hides(&["That one"]);
        lab.press("y");
        assert_eq!(value(&lab, "API_KEY").unwrap(), "first-value");

        lab.vault().put("API_KEY", b"only-here", true).unwrap();
        lab.open();
        lab.press("\t\thv\nb");
        lab.says("That one isn't in any commit, so nobody can get it back.");
        lab.press("n");
        assert_eq!(value(&lab, "API_KEY").unwrap(), "only-here");
    }

    #[test]
    fn a_vault_without_a_key_only_tells_what_everybody_knows() {
        let mut lab = lab_with_history("locked");
        lab.press("lh\nx");
        lab.says("You have locked this vault");
        lab.press("<<<l");
        // The next one has never had access.
        lab.app.isolated_key = Some(new_key().0);
        lab.open();
        lab.shows(&["[LOCKED]", "Changed By"]);
        lab.press("h\n");
        lab.shows(&["eu-west-1", "Bob <bob@example.com>"]);
        for key in ["x", "c", "\n"] {
            lab.press(key);
            lab.says("Your environment can't open the vault as it was then.");
            lab.press("<");
        }
        // The vault still has the same key, so it isn't necessary to know it.
        lab.press("vvby");
        lab.says("'GONE' has its old value.");
    }

    #[test]
    fn a_warning_names_those_who_still_know_a_value() {
        let mut lab = Lab::new("former");
        let (_, eve) = new_key();
        let mut vault = lab.vault();
        vault.share(&eve).unwrap();
        vault.put("API_KEY", b"known-to-eve", true).unwrap();
        vault.put("REGION", b"eu-central-1", false).unwrap();
        lab.commit("Alice", 5, "Add the vault");
        vault.revoke(std::slice::from_ref(&eve), false).unwrap();
        vault.put("API_KEY", b"new", true).unwrap();
        vault.put("REGION", b"eu-west-1", false).unwrap();
        lab.commit("Alice", 6, "Eve has left");
        lab.open();
        lab.press("\t\thv\nvb");
        lab.says("Bring back the value of 'REGION'");
        lab.hides(&["Whoever has lost access"]);
        lab.press("nkb");
        let key = eve.to_slv_string().unwrap();
        lab.says(&format!("may still know it: {}", &key[..20]));
        lab.press("y");
        let value = lab.vault().get("API_KEY").unwrap().value_string();
        assert_eq!(value.unwrap(), "known-to-eve");
    }

    #[test]
    fn a_vault_without_commits_has_nothing_to_tell() {
        let mut lab = Lab::new("empty");
        lab.vault().put("API_KEY", b"x", true).unwrap();
        lab.open();
        lab.hides(&["Changed By", "h: History"]);
        lab.press("h");
        lab.shows(&["Not committed yet", "Added: API_KEY"]);
        // As soon as there is a commit, a reload shows it.
        lab.commit("Alice", 5, "Add the vault");
        lab.press("r");
        lab.wait();
        lab.shows(&["Alice", "Add the vault"]);
        lab.hides(&["Not committed yet"]);

        let elsewhere = std::env::temp_dir().join(format!("slv-{}.slv.yaml", std::process::id()));
        fs::copy(&lab.file, &elsewhere).unwrap();
        lab.app.open_vault(elsewhere.clone());
        lab.wait();
        lab.press("h");
        lab.shows(&[&VaultError::NoHistory.to_string()]);
        fs::remove_file(elsewhere).unwrap();
    }
}
