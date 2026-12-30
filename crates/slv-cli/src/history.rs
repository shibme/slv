//! What has happened to a vault, and how a value from another time comes back.

use crate::confirm;
use crate::output::{
    TableCell, TableColumn, one_line, print_file, render_light_table, say, write_out,
};
use chrono::Local;
use clap::ValueEnum;
use slv_core::export;
use slv_core::history::{Entry, Names, VaultRepository};
use slv_core::notices;
use slv_core::session;
use slv_core::vaults::{Vault, VaultError};
use slv_tui::support::terminal_width;
use std::io::IsTerminal;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Format {
    Json,
    #[value(alias = "yml")]
    Yaml,
}

/// Shows who has changed the vault, or only one of its secrets. It takes no key.
pub fn show(vault_file: &str, name: Option<&str>, format: Option<Format>) -> Result<(), String> {
    let repository = VaultRepository::of(vault_file).map_err(|e| e.to_string())?;
    let history = repository.history(None, None).map_err(|e| e.to_string())?;
    if let Some(gap) = history.gap {
        notices::add(gap.explain(vault_file));
    }
    let of_item = name.map(|name| history.of_item(name));
    if of_item.as_ref().is_some_and(Vec::is_empty) {
        return Err(format!("item {} not found", name.unwrap_or_default()));
    }
    let entries = of_item.as_ref().unwrap_or(&history.entries);
    let names = Names::of(history.readers());
    match format {
        Some(format) => {
            let format = match format {
                Format::Json => export::Format::Json,
                Format::Yaml => export::Format::Yaml,
            };
            let text = export::export_history(format, entries, &names)?;
            print_file(text.as_bytes());
        }
        None if entries.is_empty() => say!("No changes found"),
        None => {
            let is_terminal = std::io::stdout().is_terminal();
            let width = is_terminal.then(terminal_width).flatten();
            write_out(table(entries, &names, width).as_bytes());
        }
    }
    Ok(())
}

/// A table that fits into the terminal, unless that is very small.
fn table(entries: &[Entry], names: &Names, terminal_width: Option<usize>) -> String {
    let rows = entries.iter().map(|entry| -> [String; 5] {
        let what = entry.summary(names).join("\n");
        match &entry.commit {
            Some(commit) => {
                let date = commit.date.with_timezone(&Local);
                [
                    date.format("%d-%b-%Y %H:%M:%S").to_string(),
                    commit.author.clone(),
                    what,
                    commit.short_id.clone(),
                    commit.title().to_string(),
                ]
            }
            None => ["Not committed yet", "", &what, "", ""].map(str::to_string),
        }
    });
    let rows: Vec<_> = rows.collect();
    let longest = |column: usize| {
        let lines = rows.iter().flat_map(|row| row[column].lines());
        lines.map(|line| one_line(line).width()).max().unwrap_or(0)
    };
    let wanted = [longest(1).min(18), longest(2).min(44), longest(4).min(32)];
    let [who, what, message] = match terminal_width {
        // Every column has a line and two spaces around it.
        Some(width) => share(width.saturating_sub(longest(0) + longest(3) + 16), wanted),
        None => wanted,
    };
    let columns = [None, Some(who), Some(what), None, Some(message)].map(|max_width| TableColumn {
        min_width: 0,
        max_width,
        align_right: false,
    });
    let headers = ["When", "Who", "What", "Commit", "Message"];
    let cells = rows.into_iter().map(|row| row.map(TableCell::plain).into());
    render_light_table(&headers, &cells.collect::<Vec<_>>(), Some(&columns))
}

/// Divides a line between columns. Those that need less than their part leave the rest to the others.
fn share<const N: usize>(mut width: usize, wanted: [usize; N]) -> [usize; N] {
    const NARROWEST: usize = 12;
    let mut order: Vec<usize> = (0..N).collect();
    order.sort_by_key(|&column| wanted[column]);
    let mut widths = wanted;
    for (place, column) in order.into_iter().enumerate() {
        let part = width / (N - place);
        widths[column] = wanted[column].min(part.max(NARROWEST));
        width = width.saturating_sub(widths[column]);
    }
    widths
}

/// The vault as it was at a commit. It is open, unless only an item in plain text is wanted.
pub fn open_at(vault_file: &str, commit: &str, name: Option<&str>) -> Result<Vault, String> {
    let repository = VaultRepository::of(vault_file).map_err(|e| e.to_string())?;
    let old = repository.vault_at(commit).map_err(|e| e.to_string())?;
    let needs_key = match name {
        None => true,
        Some(name) => {
            check_item(&repository, &old, commit, name)?;
            old.get(name).is_ok_and(|item| !item.is_plaintext())
        }
    };
    if needs_key {
        unlock(&repository, &old, commit)?;
    }
    Ok(old)
}

fn unlock(repository: &VaultRepository, old: &Vault, commit: &str) -> Result<(), String> {
    let secret_key = session::get_secret_key().map_err(|e| e.to_string())?;
    let result = repository.unlock(old, &secret_key);
    result.map_err(|error| match error {
        VaultError::NotAccessible => {
            format!("your environment can't read the vault as it was at {commit}")
        }
        error => error.to_string(),
    })
}

/// Whoever looks for a removed secret knows the commit that has removed it. The value is in the one
/// before.
fn check_item(
    repository: &VaultRepository,
    old: &Vault,
    commit: &str,
    name: &str,
) -> Result<(), String> {
    if old.item_exists(name) {
        return Ok(());
    }
    let before = format!("{commit}~1");
    let vault = repository.vault_at(&before);
    Err(match vault.is_ok_and(|vault| vault.item_exists(name)) {
        true => format!("item {name} not found at {commit}, which has removed it. Use {before}"),
        false => format!("item {name} not found at {commit}"),
    })
}

/// Brings back secrets with the values that they had at a commit.
pub fn restore(
    vault_file: &str,
    names: &[String],
    commit: &str,
    force: bool,
) -> Result<(), String> {
    let mut vault = Vault::open(vault_file).map_err(|e| e.to_string())?;
    let repository = VaultRepository::of(vault_file).map_err(|e| e.to_string())?;
    let old = repository.vault_at(commit).map_err(|e| e.to_string())?;
    for name in names {
        check_item(&repository, &old, commit, name)?;
    }
    let is_different = |name: &&String| vault.spec.data.get(*name) != old.spec.data.get(*name);
    let names: Vec<String> = names.iter().filter(is_different).cloned().collect();
    if names.is_empty() {
        say!("The vault {vault_file} has the same value already");
        return Ok(());
    }
    let mut existing: Vec<_> = names.iter().map(String::as_str).collect();
    existing.retain(|name| vault.item_exists(name));
    if !force && !existing.is_empty() {
        let history = repository.history(None, None).map_err(|e| e.to_string())?;
        let mut lost = existing.clone();
        lost.retain(|name| history.is_only_in_file(name));
        let existing = existing.join(", ");
        let mut question = format!("{existing}: replace the value of today? (y/n): ");
        if !lost.is_empty() {
            let warning = "the value of today isn't in any commit, so nobody can get it back";
            question = format!("{}: {warning}\n{question}", lost.join(", "));
        }
        let otherwise =
            format!("the vault has a newer value of {existing}. Use --force to replace it");
        if !confirm(&question, "y", &otherwise)? {
            say!("Operation aborted");
            return Ok(());
        }
    }
    let mut result = vault.restore(&names, &old);
    if result == Err(VaultError::Locked) {
        unlock(&repository, &old, commit)?;
        result = vault.restore(&names, &old);
    }
    result.map_err(|e| e.to_string())?;
    let list = names.join(", ");
    say!("Successfully restored {list} from {commit} into the vault {vault_file}");

    let former = repository.former_readers(&old, &names, &vault);
    let former = former.map_err(|e| e.to_string())?;
    if !former.is_empty() {
        let who = Names::of(former.clone());
        let who: Vec<_> = former.iter().map(|reader| who.name_of(reader)).collect();
        notices::add(format!(
            "whoever has lost access may still know what was restored: {}. A new value is safer",
            who.join(", ")
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_share_what_fits_into_the_terminal() {
        assert_eq!(share(57, [5, 28, 21]), [5, 28, 21]);
        assert_eq!(share(37, [5, 28, 21]), [5, 16, 16]);
        assert_eq!(share(48, [5, 18, 32]), [5, 18, 25]);
        // Below that, nobody could read it.
        assert_eq!(share(10, [5, 28, 21]), [5, 12, 12]);
    }
}
