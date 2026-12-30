//! Notices when vaults change, for example because of `git pull`, and when there is a new commit.
//! Then it tells the page.

use crate::shared::Shared;
use serde_json::json;
use slv_core::{helpers, history};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::mpsc::Sender;
use tokio::task::JoinHandle;

/// How often SLV looks at the vaults that it knows.
const PAUSE: Duration = Duration::from_millis(1500);
/// New ones are only found by looking everywhere, which takes longer.
const SEARCH_PAUSE: Duration = Duration::from_secs(9);
/// In a very large folder, only the nearest vaults are found.
pub const PATIENCE: Duration = Duration::from_millis(1200);

type Files = BTreeMap<String, Option<(SystemTime, u64)>>;

/// What the page would show in another way if it was different.
struct State {
    files: Files,
    /// The vault whose history is on the page, and the newest commit of its repository.
    commit: Option<(String, Option<String>)>,
}

impl State {
    fn is_other_than(&self, before: &Self) -> bool {
        let has_new_commit = match (&self.commit, &before.commit) {
            (Some((vault, commit)), Some((old_vault, old_commit))) => {
                vault == old_vault && commit != old_commit
            }
            _ => false,
        };
        self.files != before.files || has_new_commit
    }
}

pub struct Watcher(JoinHandle<()>);

impl Watcher {
    pub fn start(shared: Arc<Shared>, page: Sender<Vec<u8>>) -> Self {
        Self(tokio::spawn(async move {
            let mut known: Option<State> = None;
            let mut next_search = Instant::now();
            loop {
                let (folder, vault) = (shared.folder.clone(), shared.watched_vault());
                let is_search = next_search <= Instant::now();
                let begin = Instant::now();
                let files = known.as_ref().filter(|_| !is_search);
                let files = files.map(|state| state.files.keys().cloned().collect::<Vec<_>>());
                let look = tokio::task::spawn_blocking(move || {
                    let search = || helpers::nearby_vault_files(&folder, PATIENCE);
                    State {
                        files: look_at(&folder, files.unwrap_or_else(search)),
                        commit: vault.map(|vault| (vault.clone(), history::newest_commit(&vault))),
                    }
                });
                let Ok(state) = look.await else {
                    return;
                };
                if is_search {
                    // It must never take more than a small part of the time.
                    next_search = Instant::now() + SEARCH_PAUSE.max(begin.elapsed() * 40);
                }
                if known
                    .as_ref()
                    .is_some_and(|known| state.is_other_than(known))
                {
                    let event = json!({ "event": "changed" }).to_string();
                    if page.send(event.into_bytes()).await.is_err() {
                        return;
                    }
                }
                known = Some(state);
                tokio::time::sleep(PAUSE).await;
            }
        }))
    }

    pub fn stop(self) {
        self.0.abort();
    }
}

fn look_at(folder: &Path, files: Vec<String>) -> Files {
    let look = |file: &String| {
        let data = fs::metadata(folder.join(file)).ok()?;
        Some((data.modified().ok()?, data.len()))
    };
    files
        .into_iter()
        .map(|file| (file.clone(), look(&file)))
        .collect()
}
