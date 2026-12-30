//! What has happened to a vault, from the Git repository that it is in, and how an old value comes
//! back.

use super::environments::People;
use super::vaults::{self, Opened, Secret, Target};
use super::{Failure, Outcome};
use crate::shared::Shared;
use serde::Deserialize;
use serde_json::json;
use slv_core::export;
use slv_core::history::{Event, Names, VaultRepository};
use slv_core::vaults::{Vault, VaultError};
use std::collections::BTreeMap;
use std::time::Duration;

/// Only a repository with very many commits takes longer. The page then shows what was found.
const PATIENCE: Duration = Duration::from_secs(5);

/// Everything that is known about the past of a vault. Most of it takes no key.
pub fn list(shared: &Shared, target: Target) -> Outcome {
    let Opened { vault, version } = vaults::read(shared, &target.path)?;
    let file = vaults::file_of(shared, &target.path)?;
    shared.watch_repository_of(&file);
    let Some(repository) = VaultRepository::find(&file)? else {
        return Ok(json!({
            "version": version,
            "isInGit": false,
            "gap": null,
            "entries": [],
            "lastChanges": {},
        }));
    };
    let mut key = shared.access().key;
    let history = repository.history(Some(PATIENCE), key.as_ref())?;
    let reader = key.as_mut().and_then(|key| key.public_key(false).ok());
    let (people, names) = (People::known(shared), Names::of(history.readers()));
    let mut entries = Vec::new();
    for entry in &history.entries {
        let mut details = export::describe_entry(entry, &names)?;
        if let Some(commit) = &entry.commit {
            details["shortId"] = commit.short_id.as_str().into();
        }
        let changes = entry.in_order(&names).into_iter();
        let details_of_changes = details["changes"].as_array_mut().into_iter().flatten();
        for (change, details) in changes.zip(details_of_changes) {
            match &change.event {
                Event::Item(item) => {
                    let is_reader = |reader| history.is_readable_by(item, reader);
                    let can_read =
                        item.plaintext.is_some() || reader.as_ref().is_some_and(is_reader);
                    details["canRead"] = can_read.into();
                    details["canRestore"] = (can_read || history.fits(item, &vault)).into();
                }
                Event::Access { reader, .. } => {
                    let mut card = people.describe(reader)?;
                    if card["name"].is_null() {
                        // Somebody who has left the profile still has a name in its past.
                        card["name"] = details["name"].clone();
                    }
                    details["reader"] = card;
                }
                _ => {}
            }
        }
        entries.push(details);
    }
    let gap = history.gap.map(|gap| {
        let remedy = gap.remedy(&target.path);
        json!({ "reason": gap.reason(), "remedy": remedy })
    });
    let last_changes = history.last_changes().into_iter();
    let last_changes = last_changes.map(|(name, entry)| {
        let commit = entry.commit.as_ref();
        (name, commit.map(|commit| &commit.id))
    });
    Ok(json!({
        "version": version,
        "isInGit": true,
        "gap": gap,
        "entries": entries,
        "lastChanges": last_changes.collect::<BTreeMap<_, _>>(),
    }))
}

/// The vault as it was at a commit. If the environment of the user can open it, it is open.
pub fn open(
    shared: &Shared,
    path: &str,
    commit: &str,
) -> Result<(VaultRepository, Vault), Failure> {
    let repository = VaultRepository::of(&vaults::file_of(shared, path)?)?;
    let vault = repository.vault_at(commit)?;
    if let Some(key) = shared.access().key {
        let _ = repository.unlock(&vault, &key);
    }
    Ok((repository, vault))
}

/// The same failure as for the vault of today would be misleading.
pub fn explain(error: VaultError) -> Failure {
    match error {
        VaultError::Locked | VaultError::NotAccessible => Failure::new(
            "locked",
            "Your environment can't open the vault as it was then.",
        ),
        error => error.into(),
    }
}

#[derive(Deserialize)]
pub struct Restore {
    #[serde(flatten)]
    secret: Secret,
    /// Only look at what would happen.
    #[serde(default)]
    preview: bool,
}

/// Gives a secret the value that it had at a commit. Who can read the vault doesn't change.
pub fn restore(shared: &Shared, Restore { secret, preview }: Restore) -> Outcome {
    let commit = secret.commit.ok_or("Only a commit has old values.")?;
    let _files = shared.files();
    let mut vault = vaults::read_to_change(shared, &secret.target)?.vault;
    let (repository, old) = open(shared, &secret.target.path, &commit)?;
    let names = [secret.name];
    if preview {
        let history = repository.history(None, None)?;
        let former = repository.former_readers(&old, &names, &vault)?;
        let known = Names::of(former.clone());
        let former: Vec<_> = former.iter().map(|reader| known.name_of(reader)).collect();
        return Ok(json!({
            "former": former,
            "isLost": history.is_only_in_file(&names[0]),
            "isNew": !vault.item_exists(&names[0]),
        }));
    }
    vault.restore(&names, &old).map_err(explain)?;
    shared.log("restored", &names[0], &secret.target.path);
    vaults::open(shared, secret.target)
}
