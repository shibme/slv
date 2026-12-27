//! Finds the vaults in a folder.

use crate::vaults::is_vault_file_name;
use std::collections::VecDeque;
use std::fs::{self, DirEntry};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Folders that have many files, but no vaults.
const WITHOUT_VAULTS: [&str; 2] = [".git", "node_modules"];

fn read_sorted(dir: &Path) -> io::Result<Vec<DirEntry>> {
    let mut entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_key(DirEntry::file_name);
    Ok(entries)
}

/// True for a folder itself, but not for a link to one, because links can lead around in circles.
fn is_folder(entry: &DirEntry) -> bool {
    entry.file_type().is_ok_and(|kind| kind.is_dir())
}

fn is_vault(entry: &DirEntry) -> bool {
    is_vault_file_name(&entry.file_name().to_string_lossy()) && !entry.path().is_dir()
}

/// Lists the vaults in a folder, and with `recursive` also those in all folders below it. The
/// current folder is used if none is given.
pub fn list_vault_files(dir: &str, recursive: bool) -> Result<Vec<String>, String> {
    let base = match dir {
        "" => std::env::current_dir().map_err(|error| error.to_string())?,
        dir => PathBuf::from(dir),
    };
    let entries = read_sorted(&base).map_err(|error| error.to_string())?;
    let mut found = Vec::new();
    collect(entries, Path::new(""), recursive, &mut found);
    Ok(found)
}

fn collect(entries: Vec<DirEntry>, below: &Path, recursive: bool, found: &mut Vec<String>) {
    for entry in entries {
        let path = below.join(entry.file_name());
        if is_folder(&entry) {
            // A folder that this user can't read is no reason to leave out all the others.
            if recursive && let Ok(entries) = read_sorted(&entry.path()) {
                collect(entries, &path, recursive, found);
            }
        } else if is_vault(&entry) {
            found.push(path.to_string_lossy().into_owned());
        }
    }
}

/// Finds vaults to suggest while somebody types: those in a folder and in all below it, the
/// nearest first. What takes longer than `patience` is left out.
pub fn nearby_vault_files(base: &Path, patience: Duration) -> Vec<String> {
    let begin = Instant::now();
    let mut found = Vec::new();
    let mut folders = VecDeque::from([PathBuf::new()]);
    // Nobody has a project in there, but the whole computer.
    let only_here = base.parent().is_none() || Some(base) == std::env::home_dir().as_deref();
    while let Some(folder) = folders.pop_front()
        && begin.elapsed() < patience
    {
        for entry in read_sorted(&base.join(&folder)).unwrap_or_default() {
            let name = entry.file_name();
            let path = folder.join(&name);
            if is_folder(&entry) {
                if !only_here && !WITHOUT_VAULTS.iter().any(|other| name == *other) {
                    folders.push_back(path);
                }
            } else if is_vault(&entry) {
                found.push(path.to_string_lossy().into_owned());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names have slashes on every system, to compare them.
    fn with_slashes(files: Vec<String>) -> Vec<String> {
        let files = files.into_iter().map(|file| file.replace('\\', "/"));
        files.collect()
    }

    fn folder_with(files: &[&str]) -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        for file in files {
            let path = temp.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        temp
    }

    #[test]
    fn vaults_are_found_by_their_name() {
        let temp = folder_with(&[
            "b.slv.yaml",
            "a/deep/x.slv.yml",
            "c.slv",
            "a/z.slv.yaml",
            "values.yaml",
            "folder.slv/no.txt",
        ]);
        let list = |recursive| {
            with_slashes(list_vault_files(temp.path().to_str().unwrap(), recursive).unwrap())
        };
        assert_eq!(list(false), ["b.slv.yaml", "c.slv"]);
        assert_eq!(
            list(true),
            ["a/deep/x.slv.yml", "a/z.slv.yaml", "b.slv.yaml", "c.slv"]
        );
        assert!(list_vault_files("/does/not/exist", true).is_err());
    }

    #[test]
    fn the_nearest_vaults_come_first_and_only_as_long_as_there_is_time() {
        let temp = folder_with(&[
            "a/deep/x.slv.yaml",
            "node_modules/n.slv.yaml",
            ".git/g.slv.yaml",
            ".config/c.slv.yaml",
            "z.slv.yaml",
        ]);
        let find = |patience| with_slashes(nearby_vault_files(temp.path(), patience));
        assert_eq!(
            find(Duration::from_secs(60)),
            ["z.slv.yaml", ".config/c.slv.yaml", "a/deep/x.slv.yaml"]
        );
        assert!(find(Duration::ZERO).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn links_and_locked_folders_are_no_problem() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = folder_with(&["app/a.slv.yaml", "locked/l.slv.yaml", "z.slv.yaml"]);
        let base = temp.path();
        // Two links that lead back would be over a million million ways to the same file.
        symlink("..", base.join("app/up")).unwrap();
        symlink(".", base.join("app/here")).unwrap();
        symlink("a.slv.yaml", base.join("app/link.slv.yaml")).unwrap();
        symlink("app", base.join("folder.slv.yaml")).unwrap();
        let set_mode = |mode| {
            let mode = fs::Permissions::from_mode(mode);
            fs::set_permissions(base.join("locked"), mode).unwrap();
        };
        set_mode(0o000);
        // The administrator may read everything.
        let is_locked = fs::read_dir(base.join("locked")).is_err();
        let mut expected = vec!["app/a.slv.yaml", "app/link.slv.yaml", "z.slv.yaml"];
        if !is_locked {
            expected.insert(2, "locked/l.slv.yaml");
        }
        let listed = list_vault_files(base.to_str().unwrap(), true).unwrap();
        let mut nearby = nearby_vault_files(base, Duration::from_secs(60));
        set_mode(0o700);
        nearby.sort();
        assert_eq!(listed, expected);
        assert_eq!(nearby, expected);
    }
}
