//! Profiles: the address book of a team.

use super::{Failure, Outcome};
use crate::shared::Shared;
use crate::terminal::Question;
use serde::Deserialize;
use serde_json::{Value, json};
use slv_core::profiles::{self, Profile, format_duration, parse_duration};
use std::collections::BTreeMap;

pub fn describe(profile: &Profile, is_active: bool) -> Value {
    let environments = profile.list_known_envs();
    let root = profile.get_known_root().ok().flatten();
    let mut card = json!({
        "name": profile.name(),
        "isActive": is_active,
        "canWrite": profile.is_push_supported(),
        "environments": environments.as_ref().map_or(0, Vec::len),
        "root": root.map(|env| env.name),
        "problem": environments.err().map(|error| error.to_string()),
    });
    if let Ok(details) = profile.details() {
        card["type"] = details.remote_type.into();
        card["address"] = details.address.into();
        card["branch"] = details.branch.into();
        card["isReadOnly"] = details.read_only.into();
        card["hasCredentials"] = details.has_credentials.into();
        card["syncedAt"] = details.synced_at.timestamp_millis().into();
        card["interval"] = format_duration(details.sync_interval).into();
    }
    card
}

pub fn list(shared: &Shared) -> Outcome {
    let _profiles = shared.profiles();
    let active = profiles::get_active_profile_name().unwrap_or_default();
    let cards = profiles::list()?.into_iter().map(|name| {
        let is_active = name == active;
        match profiles::get(&name) {
            Ok(profile) => describe(&profile, is_active),
            Err(error) => {
                json!({ "name": name, "isActive": is_active, "problem": error.to_string() })
            }
        }
    });
    let remotes = profiles::list_remote_names().into_iter().map(|name| {
        let args = profiles::get_remote_type_args(name).iter().map(|arg| {
            json!({ "name": arg.name, "isRequired": arg.required, "isSecret": arg.sensitive })
        });
        (name.to_string(), args.collect::<Value>())
    });
    Ok(json!({
        "profiles": cards.collect::<Vec<_>>(),
        "remotes": Value::Object(remotes.collect()),
    }))
}

#[derive(Deserialize)]
pub struct New {
    name: String,
    #[serde(rename = "type")]
    remote_type: String,
    #[serde(default, rename = "isReadOnly")]
    is_read_only: bool,
    #[serde(default)]
    interval: String,
    config: BTreeMap<String, String>,
    /// The user has agreed that others on the way could read the credentials.
    #[serde(default, rename = "allowExposed")]
    allow_exposed: bool,
}

pub fn create(shared: &Shared, new: New) -> Outcome {
    let interval = match new.interval.trim() {
        "" => profiles::DEFAULT_SYNC_INTERVAL,
        text => parse_duration(text)?,
    };
    let mut config = new.config;
    config
        .values_mut()
        .for_each(|value| *value = value.trim().to_string());
    config.retain(|_, value| !value.is_empty());
    let args = profiles::get_remote_type_args(&new.remote_type);
    if let Some(arg) = args
        .iter()
        .find(|arg| arg.required && !config.contains_key(arg.name))
    {
        return Err(format!("The profile needs a value for {}.", arg.name).into());
    }
    let _profiles = shared.profiles();
    let name = new.name.trim();
    profiles::new(
        name,
        &new.remote_type,
        new.is_read_only,
        interval,
        config,
        new.allow_exposed,
    )?;
    shared.log("created", name, "profile");
    Ok(Value::Null)
}

#[derive(Deserialize)]
pub struct ByName {
    name: String,
}

pub fn activate(shared: &Shared, ByName { name }: ByName) -> Outcome {
    let _profiles = shared.profiles();
    profiles::set_active_profile(&name)?;
    shared.log("now in use", name, "profile");
    Ok(Value::Null)
}

pub fn sync(shared: &Shared, ByName { name }: ByName) -> Outcome {
    let _profiles = shared.profiles();
    profiles::get(&name)?.pull()?;
    shared.log("synced", name, "profile");
    Ok(Value::Null)
}

/// Only the copy on this computer goes away.
pub fn delete(shared: &Shared, ByName { name }: ByName) -> Outcome {
    let question = Question::Confirm {
        text: format!("Remove the profile {name} from this computer?"),
        details: vec!["Its repository or server stays as it is.".to_string()],
        needs_y: false,
    };
    shared.ask(question).ok_or_else(Failure::declined)?;
    let _profiles = shared.profiles();
    profiles::delete(&name)?;
    shared.log("removed", name, "profile");
    Ok(Value::Null)
}
