//! The files in the folder, to choose one from.

use super::{Failure, Outcome, is_inside, place};
use crate::shared::Shared;
use serde::Deserialize;
use serde_json::json;
use std::fs;
use std::path::PathBuf;

/// Nobody looks for a file in a longer list.
const MAX_FILES: usize = 2000;
/// Larger files have no settings in them.
const MAX_SIZE: u64 = 8 * 1024 * 1024;
const HIDDEN: [&str; 3] = [".git", "node_modules", ".DS_Store"];

#[derive(Deserialize)]
pub struct Folder {
    #[serde(default)]
    folder: String,
}

pub fn list(shared: &Shared, Folder { folder }: Folder) -> Outcome {
    let target = place(shared, &folder)?;
    if !is_inside(shared, &target) {
        return Err(format!("{folder} isn't there.").into());
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(target)?.flatten().take(MAX_FILES) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        // Links can lead anywhere.
        if HIDDEN.contains(&name.as_str()) || kind.is_symlink() {
            continue;
        }
        let size = entry.metadata().map_or(0, |data| data.len());
        entries.push((!kind.is_dir(), name, size));
    }
    entries.sort_by_key(|(is_file, name, _)| (*is_file, name.to_lowercase()));
    let entries = entries.into_iter();
    let entries = entries
        .map(|(is_file, name, size)| json!({ "name": name, "isFolder": !is_file, "size": size }));
    Ok(json!({ "folder": folder, "entries": entries.collect::<Vec<_>>() }))
}

/// A file in the folder. It has to be there itself, and not just a link to it.
pub fn find(shared: &Shared, path: &str) -> Result<PathBuf, Failure> {
    let file = place(shared, path)?;
    let data = fs::symlink_metadata(&file).map_err(|error| format!("{path}: {error}"))?;
    if !data.is_file() {
        return Err(format!("{path} is not a file.").into());
    }
    if data.len() > MAX_SIZE {
        return Err(format!("{path} is too large.").into());
    }
    Ok(file)
}
