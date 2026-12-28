//! What the page shows about SLV itself.

use super::environments::People;
use super::{Failure, Outcome, profiles, shown_path};
use crate::browser;
use crate::preferences;
use crate::shared::Shared;
use crate::terminal::Question;
use serde_json::{Value, json};
use slv_core::config;
use slv_core::environments::Environment;

/// The environment of the user, and whether SLV has its key.
pub fn me(shared: &Shared) -> Value {
    let access = shared.access();
    let people = People::known(shared);
    let own = Environment::get_self();
    let status = match (&access.key, &access.problem) {
        (Some(_), _) => "open",
        (None, Some(_)) => "closed",
        (None, None) if own.is_some() => "closed",
        (None, None) => "none",
    };
    let env = people.in_use(shared).or_else(|| own.clone());
    json!({
        "status": status,
        "problem": access.problem,
        "environment": env.map(|env| people.card(&env)),
        "isRegistered": own.is_some(),
    })
}

pub fn state(shared: &Shared) -> Outcome {
    let profile = slv_core::profiles::get_active_profile().ok();
    Ok(json!({
        "version": config::VERSION,
        "commit": config::FULL_COMMIT,
        "builtAt": config::COMMIT_DATE,
        "release": config::RELEASE_URL,
        "rust": config::RUST_VERSION.split_whitespace().next(),
        "platform": format!("{}/{}", config::os_name(), config::arch_name()),
        "website": config::WEBSITE,
        "data": config::get_app_data_dir().map_or(String::new(), |dir| shown_path(&dir)),
        "folder": shown_path(&shared.folder),
        "idle": shared.idle.as_secs(),
        "isRemote": browser::is_remote(),
        "preferences": preferences::load(),
        "me": me(shared),
        "profile": profile.map(|profile| profiles::describe(&profile, true)),
    }))
}

/// Deletes everything that SLV keeps on this computer, but no vaults.
pub fn reset(shared: &Shared) -> Outcome {
    let mut details =
        vec!["All profiles and your environment go away. Vaults stay as they are.".to_string()];
    if let Some(env) = Environment::get_self() {
        details.push(format!(
            "Without a copy of its secret binding, nobody can use {} any more.",
            env.name
        ));
    }
    let question = Question::Confirm {
        text: "Delete everything that SLV keeps on this computer?".to_string(),
        details,
        needs_y: true,
    };
    shared.ask(question).ok_or_else(Failure::declined)?;
    let _profiles = shared.profiles();
    config::reset_app_data_dir()?;
    shared.log("reset", "SLV on this computer", "");
    shared.quit();
    Ok(Value::Null)
}

/// The same for the terminal.
pub fn who(shared: &Shared) -> String {
    let me = me(shared);
    let name = me["environment"]["name"].as_str().unwrap_or_default();
    let name = if name.is_empty() {
        "without a name"
    } else {
        name
    };
    match me["status"].as_str() {
        Some("open") => format!("{name}, can read secrets"),
        Some("closed") => format!(
            "not open: {}",
            me["problem"].as_str().unwrap_or("there is no key")
        ),
        _ => "none yet, so you can only add secrets".to_string(),
    }
}
