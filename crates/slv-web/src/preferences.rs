//! What the user likes. The browser can't keep that, because the page has a new address every time,
//! and nothing should stay there anyway.

use serde::{Deserialize, Serialize};
use slv_core::{commons, config};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    /// Without one, the page looks like the rest of the system.
    pub theme: Option<Theme>,
    pub is_guide_open: bool,
    /// The folders at the side of the vaults are folded away.
    pub is_tree_hidden: bool,
}

fn file() -> Option<PathBuf> {
    Some(config::get_app_data_dir().ok()?.join("web.json"))
}

/// Without a file, or with a damaged one, everything is as in the beginning.
pub fn load() -> Preferences {
    let text = file().and_then(|file| fs::read(file).ok());
    text.and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

/// If that isn't possible, the user makes the same choice again the next time.
pub fn save(preferences: &Preferences) {
    if let (Some(file), Ok(text)) = (file(), serde_json::to_vec(preferences)) {
        let _ = file.parent().map(commons::create_private_dir);
        let _ = commons::write_private(file, text);
    }
}

/// What the link tells the page, so that it never flashes in the wrong colors.
pub fn mark() -> &'static str {
    match load().theme {
        Some(Theme::Light) => ".light",
        Some(Theme::Dark) => ".dark",
        None => "",
    }
}
