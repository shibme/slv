//! What has happened to a vault, and how a value from another time comes back.

use crate::failure::Failure;
use crate::output::{
    Cell, Column, DataFormat, all, date, done, list, note, print_file, print_table,
};
use crate::{confirm, explain, missing_secrets, names_of, open_to_change};
use slv_core::export;
use slv_core::history::{Entry, Names, VaultRepository};
use slv_core::notices;
use slv_core::session;
use slv_core::vaults::{Vault, VaultError};

fn open_repository(vault_file: &str) -> Result<VaultRepository, Failure> {
    VaultRepository::of(vault_file).map_err(|error| explain(error, vault_file))
}

fn version_at(
    repository: &VaultRepository,
    vault_file: &str,
    commit: &str,
) -> Result<Vault, Failure> {
    let version = repository.vault_at(commit);
    version.map_err(|error| explain(error, vault_file))
}

/// Shows who has changed the vault, or only one of its secrets. It takes no key.
pub fn show(
    vault_file: &str,
    name: Option<&str>,
    format: Option<DataFormat>,
) -> Result<(), Failure> {
    let repository = open_repository(vault_file)?;
    let history = repository.history(None, None);
    let history = history.map_err(|error| explain(error, vault_file))?;
    if let Some(gap) = history.gap {
        notices::add(gap.explain(vault_file));
    }
    let of_item = name.map(|name| history.of_item(name));
    if let Some(name) = name
        && of_item.as_ref().is_some_and(Vec::is_empty)
    {
        return Err(missing_secrets(
            &[name],
            &format!("the history of {vault_file}"),
        ));
    }
    let entries = of_item.as_ref().unwrap_or(&history.entries);
    let names = Names::of(history.readers());
    match format {
        Some(format) => {
            let format = match format {
                DataFormat::Json => export::Format::Json,
                DataFormat::Yaml => export::Format::Yaml,
            };
            print_file(export::export_history(format, entries, &names)?.as_bytes());
        }
        None if entries.is_empty() => note!("There are no changes yet."),
        None => print(entries, &names),
    }
    Ok(())
}

fn print(entries: &[Entry], names: &Names) {
    const COLUMNS: [Column; 5] = [
        Column::name("WHEN"),
        Column::text("WHO"),
        Column::text("WHAT"),
        Column::name("COMMIT"),
        Column::text("MESSAGE"),
    ];
    let rows = entries.iter().map(|entry| -> Vec<Cell> {
        let what = entry.summary(names).join("\n");
        match &entry.commit {
            Some(commit) => vec![
                date(&commit.date).into(),
                commit.author.as_str().into(),
                what.into(),
                commit.short_id.as_str().into(),
                commit.title().into(),
            ],
            None => vec![
                "not committed yet".into(),
                "".into(),
                what.into(),
                "".into(),
                "".into(),
            ],
        }
    });
    print_table(&COLUMNS, &rows.collect::<Vec<_>>());
}

/// The vault as it was at a commit. It is open, unless only an item in plain text is wanted.
pub fn open_at(vault_file: &str, commit: &str, name: Option<&str>) -> Result<Vault, Failure> {
    let repository = open_repository(vault_file)?;
    let old = version_at(&repository, vault_file, commit)?;
    let needs_key = match name {
        None => true,
        Some(name) => {
            check_items(&repository, &old, commit, &[name])?;
            old.get(name).is_ok_and(|item| !item.is_plaintext())
        }
    };
    if needs_key {
        unlock(&repository, &old, commit)?;
    }
    Ok(old)
}

fn unlock(repository: &VaultRepository, old: &Vault, commit: &str) -> Result<(), Failure> {
    let secret_key = session::get_secret_key()?;
    let result = repository.unlock(old, &secret_key);
    result.map_err(|error| match error {
        VaultError::NotAccessible => Failure {
            text: format!("this environment can't read the vault as it was at {commit}"),
            advice: "Ask somebody who could read it at that time.".to_string(),
            ..error.into()
        },
        error => error.into(),
    })
}

/// Whoever looks for a removed secret knows the commit that has removed it. The value is in the one
/// before.
fn check_items(
    repository: &VaultRepository,
    old: &Vault,
    commit: &str,
    names: &[impl AsRef<str>],
) -> Result<(), Failure> {
    let missing = names.iter().map(AsRef::as_ref);
    let missing: Vec<&str> = missing.filter(|name| !old.item_exists(name)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let before = format!("{commit}~1");
    let vault = repository.vault_at(&before);
    let was_there = vault.is_ok_and(|vault| missing.iter().all(|name| vault.item_exists(name)));
    let advice = match (was_there, missing.len()) {
        (false, _) => String::new(),
        (_, 1) => format!("That commit has removed it. The value is in the one before: {before}"),
        _ => format!("That commit has removed them. The values are in the one before: {before}"),
    };
    Err(missing_secrets(&missing, &format!("the vault of {commit}")).with_advice(advice))
}

/// Brings back secrets with the values that they had at a commit.
pub fn restore(
    vault_file: &str,
    names: &[String],
    commit: &str,
    force: bool,
) -> Result<(), Failure> {
    let mut vault = open_to_change(vault_file)?;
    let repository = open_repository(vault_file)?;
    let old = version_at(&repository, vault_file, commit)?;
    check_items(&repository, &old, commit, names)?;
    let is_different = |name: &&String| vault.spec.data.get(*name) != old.spec.data.get(*name);
    let changed: Vec<String> = names.iter().filter(is_different).cloned().collect();
    if changed.is_empty() {
        let is_as_before = match names.len() {
            1 => "is already as it was",
            _ => "are already as they were",
        };
        let names = list(names);
        note!("{names} in {vault_file} {is_as_before} at {commit}.");
        return Ok(());
    }
    let mut existing: Vec<_> = changed.iter().map(String::as_str).collect();
    existing.retain(|name| vault.item_exists(name));
    if !force && !existing.is_empty() {
        let history = repository.history(None, None)?;
        let mut lost = existing.clone();
        lost.retain(|name| history.is_only_in_file(name));
        let value = if existing.len() == 1 {
            "value"
        } else {
            "values"
        };
        let existing = all(&existing);
        let mut question =
            format!("Replace {existing} in {vault_file} with the {value} from {commit}?");
        if !lost.is_empty() {
            let lost = all(&lost);
            question = format!(
                "The value that {lost} has today is in no commit, so nobody can get it back.\n{question}"
            );
        }
        let otherwise = Failure::from(format!("{vault_file} has a newer value of {existing}"));
        confirm(
            &question,
            otherwise.with_advice("Add --force to replace it."),
        )?;
    }
    let mut result = vault.restore(&changed, &old);
    if result == Err(VaultError::Locked) {
        unlock(&repository, &old, commit)?;
        result = vault.restore(&changed, &old);
    }
    result?;
    done!("Restored {} in {vault_file} from {commit}", list(&changed));

    let former = repository.former_readers(&old, &changed, &vault)?;
    if !former.is_empty() {
        notices::add(format!(
            "whoever has lost access may still know what was restored: {}. A new value is safer",
            names_of(&former)
        ));
    }
    Ok(())
}
